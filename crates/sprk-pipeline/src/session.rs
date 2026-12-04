//! Session orchestration (SPEC 3.2, 4.5): frames in, committed transcript lines out.
//! Deterministic and clock-free: the caller passes `now_ms` (elapsed since Start), so the
//! whole flow runs on the Linux host with fakes. The app wraps this in capture and ASR threads.
//!
//! Hard rules honored here: audio stays in memory (nothing is written but transcript text),
//! committed lines are never rewritten (rule 13), errors never carry transcript text.
use crate::caption::{Caption, Captioner};
use crate::commit::{CommitBuffer, Config};
use crate::{Segment, Speaker};
use sprk_asr::{transcribe_utterance, Engine, Vad};
use sprk_audio::echo::EchoPath;
use sprk_audio::Source;
use sprk_transcript::writer::TranscriptWriter;
use sprk_transcript::TranscriptError;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("transcript write failed: {0}")]
    Transcript(#[from] TranscriptError),
}

/// Where committed lines go. [`TranscriptWriter`] is the real one; tests use a vector.
pub trait Sink: Send {
    fn statement(&mut self, seg: &Segment) -> Result<(), SessionError>;
    fn event(&mut self, at_ms: u64, text: &str) -> Result<(), SessionError>;
}

impl Sink for TranscriptWriter {
    fn statement(&mut self, seg: &Segment) -> Result<(), SessionError> {
        let source = if seg.speaker.is_remote() {
            "system"
        } else {
            "mic"
        };
        self.append_statement(
            seg.start_ms,
            seg.end_ms,
            seg.speaker.label(),
            source,
            &seg.text,
        )?;
        Ok(())
    }
    fn event(&mut self, at_ms: u64, text: &str) -> Result<(), SessionError> {
        self.append_event(at_ms, text)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Paused,
    Ended,
}

/// Counters only (CLAUDE.md rule 4: IDs and counts, never text).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub utterances: u64,
    pub decode_errors: u64,
    pub committed: u64,
    /// Microphone utterances never decoded because they were too quiet to be anyone speaking.
    pub too_quiet: u64,
}

/// Loudest 20 ms of a microphone utterance (RMS) must reach this (about -48 dBFS) to be
/// decoded. A muted or switched-off microphone still hands over near-silence, and the
/// detector can fire on its noise; a speech model given that makes up a short word ("Okay.",
/// "So,"). Speech into a laptop or headset microphone is far louder (about -35 to -15 dBFS).
pub const ME_SPEECH_FLOOR: f32 = 0.004;
const FLOOR_WINDOW: usize = 320;

/// RMS of the loudest 20 ms window.
pub fn loudest_rms(samples: &[f32]) -> f32 {
    samples
        .chunks(FLOOR_WINDOW)
        .map(|w| (w.iter().map(|v| v * v).sum::<f32>() / w.len() as f32).sqrt())
        .fold(0.0, f32::max)
}

pub type VadFactory = Box<dyn Fn() -> Box<dyn Vad> + Send>;

struct Stream {
    vad: Box<dyn Vad>,
    enabled: bool,
    /// Elapsed ms at which this run of the stream began (shifts after each resume).
    base_ms: u64,
    /// 16 kHz samples fed since this run began.
    fed: u64,
}

/// A stream that falls this far behind the clock (device stalled, or decoding badly behind)
/// stops holding back the other stream's lines.
const STALL_MS: u64 = 7_000;
/// Slack for the detector noticing speech a moment after it begins.
const ONSET_SLACK_MS: u64 = 1_000;

pub struct Session {
    engine: Box<dyn Engine>,
    make_vad: VadFactory,
    mic: Stream,
    system: Stream,
    commit: CommitBuffer,
    sink: Box<dyn Sink>,
    remote: Speaker,
    state: State,
    stats: Stats,
    captions: Captioner,
    /// Final captions waiting for the host to send them.
    final_captions: Vec<Caption>,
    /// Echo canceller on the microphone, fed by the system stream (SPEC 4.2 layer 2).
    echo: Option<EchoPath>,
    /// Input levels for the source buttons: [Me, Others].
    meters: [crate::meter::Meter; 2],
}

impl Session {
    pub fn new(
        engine: Box<dyn Engine>,
        make_vad: VadFactory,
        sink: Box<dyn Sink>,
        cfg: Config,
    ) -> Self {
        let mic = Stream {
            vad: make_vad(),
            enabled: true,
            base_ms: 0,
            fed: 0,
        };
        let system = Stream {
            vad: make_vad(),
            enabled: true,
            base_ms: 0,
            fed: 0,
        };
        Session {
            engine,
            make_vad,
            mic,
            system,
            commit: CommitBuffer::new(cfg),
            sink,
            remote: Speaker::Others,
            state: State::Running,
            stats: Stats::default(),
            captions: Captioner::new(),
            final_captions: Vec::new(),
            meters: Default::default(),
            echo: None,
        }
    }

    /// Run the microphone through an echo canceller that uses the system stream as the
    /// reference, so speaker sound picked up by the mic is removed before transcription.
    /// Only active while both sources are on.
    pub fn with_echo_cancellation(mut self, on: bool) -> Self {
        self.echo = on.then(EchoPath::new);
        self
    }

    fn echo_active(&self) -> bool {
        self.echo.is_some() && self.mic.enabled && self.system.enabled
    }

    /// Release mic audio the canceller still holds, then start it fresh (stale reference
    /// history must not leak across a pause, a source toggle or a device change).
    fn flush_echo(&mut self) {
        if let Some(e) = self.echo.as_mut() {
            let rest = e.flush();
            *e = EchoPath::new();
            if !rest.is_empty() && self.mic.enabled && self.state == State::Running {
                self.ingest(Source::Mic, &rest);
            }
        }
    }

    /// A capture device changed, went away or came back: the echo canceller learned the old
    /// speakers, microphone and the offset between their streams, all of which are now wrong.
    /// Start it fresh so it relearns instead of muting or leaking with stale settings.
    pub fn capture_changed(&mut self) {
        self.flush_echo();
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Source toggles (SPEC 4.1). A disabled source's frames are ignored. Turning one off
    /// finishes what it was hearing; turning it back on starts its timeline at `now_ms`, so
    /// lines after the gap carry the right time (they ran early by the length of the gap).
    pub fn set_source_enabled(&mut self, source: Source, on: bool, now_ms: u64) {
        let current = match source {
            Source::Mic => self.mic.enabled,
            Source::System => self.system.enabled,
        };
        if current != on {
            self.flush_echo();
        }
        let (stream, speaker) = match source {
            Source::Mic => (&mut self.mic, Speaker::Me),
            Source::System => (&mut self.system, self.remote.clone()),
        };
        if stream.enabled == on {
            return;
        }
        stream.enabled = on;
        if on {
            if !stream.vad.reset() {
                stream.vad = (self.make_vad)();
            }
            stream.fed = 0;
            stream.base_ms = now_ms;
        } else if self.state == State::Running {
            let u = stream.vad.flush();
            let base = stream.base_ms;
            self.decode(u, base, &speaker, source);
        }
    }

    /// Label for the remote stream from now on. Already-decoded segments keep their label and
    /// committed lines are never rewritten (CLAUDE.md rule 13); unsure means `Others`.
    pub fn set_remote_speaker(&mut self, s: Speaker) {
        self.remote = if s == Speaker::Me { Speaker::Others } else { s };
    }

    /// Input levels since the last call, 0 to 1: `[Me, Others]`. Both 0 while paused.
    pub fn levels(&mut self) -> [f32; 2] {
        [self.meters[0].take(), self.meters[1].take()]
    }

    /// Feed 16 kHz mono samples that arrived for `source`. Ignored unless running.
    pub fn feed(&mut self, source: Source, samples: &[f32]) {
        if self.state != State::Running {
            return;
        }
        // The buttons' meters show what the device delivers, before echo removal, so a muted or
        // wrong device shows as flat. A source that is off shows nothing.
        match source {
            Source::Mic if self.mic.enabled => self.meters[0].push(samples),
            Source::System if self.system.enabled => self.meters[1].push(samples),
            _ => {}
        }
        if !self.echo_active() {
            self.ingest(source, samples);
            return;
        }
        let Some(echo) = self.echo.as_mut() else {
            return;
        };
        match source {
            Source::Mic => {
                echo.push_mic(samples);
                let clean = echo.take();
                if !clean.is_empty() {
                    self.ingest(Source::Mic, &clean);
                }
            }
            Source::System => {
                echo.push_reference(samples);
                let clean = echo.take();
                self.ingest(Source::System, samples);
                if !clean.is_empty() {
                    self.ingest(Source::Mic, &clean);
                }
            }
        }
    }

    fn ingest(&mut self, source: Source, samples: &[f32]) {
        let (stream, speaker) = match source {
            Source::Mic => (&mut self.mic, Speaker::Me),
            Source::System => (&mut self.system, self.remote.clone()),
        };
        if !stream.enabled {
            return;
        }
        stream.fed += samples.len() as u64;
        let utterances = stream.vad.accept(samples);
        let base = stream.base_ms;
        self.captions.push(source, samples, !utterances.is_empty());
        self.decode(utterances, base, &speaker, source);
    }

    fn decode(
        &mut self,
        utterances: Vec<sprk_asr::Utterance>,
        base_ms: u64,
        speaker: &Speaker,
        source: Source,
    ) {
        for u in utterances {
            self.stats.utterances += 1;
            if source == Source::Mic && loudest_rms(&u.samples) < ME_SPEECH_FLOOR {
                self.stats.too_quiet += 1;
                continue;
            }
            match transcribe_utterance(self.engine.as_mut(), &u) {
                Ok(segs) => {
                    // The committed decode is also the final caption (ADR-007): same text,
                    // shown now instead of after the commit delay. Never stored by the captions.
                    if self.captions.wants_final(source) {
                        let text = segs
                            .iter()
                            .map(|s| s.text.trim())
                            .filter(|t| !t.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ");
                        if !text.is_empty() {
                            let mut c = Caption {
                                speaker: speaker.clone(),
                                text,
                                stable: 0,
                                is_final: true,
                                sealed: Vec::new(),
                                utt: self.captions.finished_utt(source),
                                start_ms: segs.first().map(|s| base_ms + s.start_ms),
                            };
                            c.stable = c.word_count();
                            self.final_captions.push(c);
                        }
                    }
                    for s in segs {
                        if s.text.trim().is_empty() {
                            continue;
                        }
                        self.commit.push(Segment {
                            speaker: speaker.clone(),
                            start_ms: base_ms + s.start_ms,
                            end_ms: base_ms + s.end_ms,
                            text: s.text,
                        });
                    }
                }
                Err(_) => self.stats.decode_errors += 1,
            }
        }
    }

    /// Live captions (ADR-006): what the UI wants right now. Captions are a transient view of
    /// speech in progress; they are never committed, written or logged.
    pub fn set_captions(&mut self, on: bool, me: bool) {
        self.captions.set_wanted(on, me);
    }

    /// Captions to show now: finished utterances first (even just after a pause), then the
    /// in-progress hypotheses that are due. In-progress ones only while running and wanted.
    pub fn captions(&mut self, now_ms: u64) -> Vec<Caption> {
        let mut out = std::mem::take(&mut self.final_captions);
        if self.state == State::Running {
            let remote = self.remote.clone();
            out.extend(self.captions.poll(now_ms, self.engine.as_mut(), &remote));
        }
        out
    }

    /// Me lines the commit dropped as bleed since the last call, so the live view can take
    /// back the row it showed for them. Transient: never written or logged.
    pub fn take_dropped(&mut self) -> Vec<Segment> {
        self.commit.take_dropped()
    }

    /// Commit whatever has aged past the delay. Call about once a second.
    pub fn tick(&mut self, now_ms: u64) -> Result<Vec<Segment>, SessionError> {
        if let Some(e) = &self.echo {
            self.commit.set_soft_bleed(e.bleed_detected());
        }
        let settled = self.settled_ms(now_ms);
        let ready = self.commit.drain_ready_before(now_ms, settled);
        self.write(&ready)?;
        Ok(ready)
    }

    /// Everything before this time has been decoded on every live stream, so lines ending
    /// before it can be written without a later line from the other stream landing in front.
    fn settled_ms(&self, now_ms: u64) -> u64 {
        [&self.mic, &self.system]
            .into_iter()
            .filter(|s| s.enabled)
            .map(|s| {
                let at = |samples: u64| s.base_ms + samples * 1_000 / 16_000;
                match s.vad.pending_since() {
                    Some(p) => at(p).saturating_sub(ONSET_SLACK_MS),
                    None => at(s.fed).max(now_ms.saturating_sub(STALL_MS)),
                }
            })
            .min()
            .unwrap_or(u64::MAX)
    }

    fn write(&mut self, segs: &[Segment]) -> Result<(), SessionError> {
        for s in segs {
            self.sink.statement(s)?;
            self.stats.committed += 1;
        }
        Ok(())
    }

    /// Release speech still held by the VADs and commit everything (pause, end, panic).
    fn drain_all(&mut self, now_ms: u64) -> Result<Vec<Segment>, SessionError> {
        if let Some(e) = &self.echo {
            self.commit.set_soft_bleed(e.bleed_detected());
        }
        self.flush_echo();
        let u = self.mic.vad.flush();
        let b = self.mic.base_ms;
        self.decode(u, b, &Speaker::Me, Source::Mic);
        let u = self.system.vad.flush();
        let b = self.system.base_ms;
        let remote = self.remote.clone();
        self.decode(u, b, &remote, Source::System);
        let all = self.commit.flush(now_ms);
        self.write(&all)?;
        Ok(all)
    }

    pub fn pause(&mut self, now_ms: u64) -> Result<(), SessionError> {
        if self.state != State::Running {
            return Ok(());
        }
        self.captions.clear();
        self.drain_all(now_ms)?;
        self.sink.event(now_ms, "Transcription paused")?;
        self.state = State::Paused;
        Ok(())
    }

    /// Timestamps stay wall-clock elapsed, so the gap is visible (SPEC 4.5): fresh VADs
    /// start counting from the resume moment.
    pub fn resume(&mut self, now_ms: u64) -> Result<(), SessionError> {
        if self.state != State::Paused {
            return Ok(());
        }
        if !self.mic.vad.reset() {
            self.mic.vad = (self.make_vad)();
        }
        if !self.system.vad.reset() {
            self.system.vad = (self.make_vad)();
        }
        self.mic.fed = 0;
        self.system.fed = 0;
        self.mic.base_ms = now_ms;
        self.system.base_ms = now_ms;
        self.sink.event(now_ms, "Transcription resumed")?;
        self.state = State::Running;
        Ok(())
    }

    /// Flush and stop. The caller finalizes the file (SPEC 6.3).
    pub fn end(&mut self, now_ms: u64) -> Result<(), SessionError> {
        if self.state == State::Ended {
            return Ok(());
        }
        if self.state == State::Running {
            self.drain_all(now_ms)?;
        }
        self.state = State::Ended;
        Ok(())
    }

    /// Write an event line (source changed, call started, labeling mode changed, ...).
    /// Buffered statements are flushed first so the event lands in true order.
    pub fn event(&mut self, now_ms: u64, text: &str) -> Result<(), SessionError> {
        let ready = self.commit.flush(now_ms);
        self.write(&ready)?;
        self.sink.event(now_ms, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sprk_asr::{AsrError, Segment as AsrSeg, Utterance};
    use std::sync::{Arc, Mutex};

    /// Every fed chunk is one utterance starting at the stream's running sample count.
    struct ChunkVad {
        seen: u64,
    }
    impl Vad for ChunkVad {
        fn accept(&mut self, s: &[f32]) -> Vec<Utterance> {
            let u = Utterance {
                start_sample: self.seen,
                samples: s.to_vec(),
            };
            self.seen += s.len() as u64;
            vec![u]
        }
        fn flush(&mut self) -> Vec<Utterance> {
            vec![]
        }
    }

    /// Answers from a queue; the segment spans the whole utterance.
    struct QueueEngine(Arc<Mutex<Vec<String>>>);
    impl Engine for QueueEngine {
        fn transcribe(&mut self, s: &[f32]) -> Result<Vec<AsrSeg>, AsrError> {
            let mut q = self.0.lock().unwrap();
            if q.is_empty() {
                return Err(AsrError::Rejected);
            }
            Ok(vec![AsrSeg {
                start_ms: 0,
                end_ms: (s.len() as u64) * 1000 / 16_000,
                text: q.remove(0),
            }])
        }
    }

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);
    impl Sink for Log {
        fn statement(&mut self, s: &Segment) -> Result<(), SessionError> {
            self.0.lock().unwrap().push(format!(
                "{} {}: {}",
                s.start_ms,
                s.speaker.label(),
                s.text
            ));
            Ok(())
        }
        fn event(&mut self, at: u64, t: &str) -> Result<(), SessionError> {
            self.0.lock().unwrap().push(format!("{at} > {t}"));
            Ok(())
        }
    }

    fn make(answers: &[&str]) -> (Session, Log) {
        let q = Arc::new(Mutex::new(
            answers.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        ));
        let log = Log::default();
        let s = Session::new(
            Box::new(QueueEngine(q)),
            Box::new(|| Box::new(ChunkVad { seen: 0 })),
            Box::new(log.clone()),
            Config::default(),
        );
        (s, log)
    }

    static ONE_SEC: [f32; 16_000] = [0.1; 16_000];

    #[test]
    fn mic_and_system_get_me_and_others_in_time_order() {
        let (mut s, log) = make(&["hello team", "thanks for joining everyone"]);
        s.feed(Source::Mic, &ONE_SEC);
        s.feed(Source::System, &ONE_SEC);
        assert!(s.tick(5_000).unwrap().is_empty(), "held inside the delay");
        s.end(8_000).unwrap();
        let l = log.0.lock().unwrap().clone();
        assert_eq!(
            l,
            vec!["0 Me: hello team", "0 Others: thanks for joining everyone"]
        );
        assert_eq!(s.stats().committed, 2);
    }

    #[test]
    fn pause_flushes_writes_event_and_ignores_audio_until_resume() {
        let (mut s, log) = make(&["first statement here", "after the break we continue"]);
        s.feed(Source::Mic, &ONE_SEC);
        s.pause(2_000).unwrap();
        assert_eq!(s.state(), State::Paused);
        s.feed(Source::Mic, &ONE_SEC); // dropped
        s.resume(10_000).unwrap();
        s.feed(Source::Mic, &ONE_SEC);
        s.end(12_000).unwrap();
        let l = log.0.lock().unwrap().clone();
        assert_eq!(
            l,
            vec![
                "0 Me: first statement here",
                "2000 > Transcription paused",
                "10000 > Transcription resumed",
                "10000 Me: after the break we continue",
            ]
        );
    }

    #[test]
    fn a_muted_mic_beside_remote_speech_writes_no_me_lines() {
        // The engine hands out the next answer for any audio it is given, so a decode of the
        // muted mic would show up as a Me line.
        let (mut s, log) = make(&[
            "we can go through the process",
            "all right so then the annual review",
        ]);
        let muted = [0.0f32; 16_000];
        // Near-silence with a little hiss, as a muted microphone can still deliver.
        let hiss: Vec<f32> = (0..16_000)
            .map(|i| if i % 2 == 0 { 0.002 } else { -0.002 })
            .collect();
        s.feed(Source::Mic, &muted);
        s.feed(Source::Mic, &hiss);
        s.feed(Source::System, &ONE_SEC);
        s.feed(Source::System, &ONE_SEC);
        s.end(10_000).unwrap();
        let l = log.0.lock().unwrap().clone();
        assert!(l.iter().all(|x| !x.contains("Me:")), "{l:?}");
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(s.stats().too_quiet, 2);
    }

    #[test]
    fn quiet_but_real_speech_on_the_mic_is_kept() {
        let (mut s, log) = make(&["can you hear me"]);
        // About -34 dBFS: a soft voice on a laptop microphone.
        let soft: Vec<f32> = (0..16_000)
            .map(|i| if i % 2 == 0 { 0.02 } else { -0.02 })
            .collect();
        s.feed(Source::Mic, &soft);
        s.end(5_000).unwrap();
        assert_eq!(log.0.lock().unwrap().clone(), vec!["0 Me: can you hear me"]);
        assert_eq!(loudest_rms(&[0.0; 10]), 0.0);
    }

    #[test]
    fn disabled_source_is_ignored() {
        let (mut s, log) = make(&["only the mic speaks"]);
        s.set_source_enabled(Source::System, false, 0);
        s.feed(Source::System, &ONE_SEC);
        s.feed(Source::Mic, &ONE_SEC);
        s.end(3_000).unwrap();
        assert_eq!(log.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn re_enabled_source_restarts_its_timeline_at_the_toggle() {
        let (mut s, log) = make(&["before", "after the gap"]);
        s.feed(Source::Mic, &ONE_SEC);
        s.set_source_enabled(Source::Mic, false, 2_000);
        s.feed(Source::Mic, &ONE_SEC); // ignored while off
        s.set_source_enabled(Source::Mic, true, 32_000);
        s.feed(Source::Mic, &ONE_SEC);
        s.end(40_000).unwrap();
        let l = log.0.lock().unwrap().clone();
        assert_eq!(l, vec!["0 Me: before", "32000 Me: after the gap"]);
    }

    #[test]
    fn remote_label_applies_to_new_audio_only_and_me_is_never_remote() {
        let (mut s, log) = make(&["from others before naming", "now it is a named one to one"]);
        s.feed(Source::System, &ONE_SEC);
        s.set_remote_speaker(Speaker::Named("Sam Sample".into()));
        s.feed(Source::System, &ONE_SEC);
        s.set_remote_speaker(Speaker::Me); // refused: falls back to Others
        s.end(5_000).unwrap();
        let l = log.0.lock().unwrap().clone();
        assert!(l[0].contains("Others: from others"));
        assert!(l[1].contains("Sam Sample: now it is"));
    }

    #[test]
    fn decode_errors_are_counted_not_fatal() {
        let (mut s, log) = make(&[]);
        s.feed(Source::Mic, &ONE_SEC);
        s.end(2_000).unwrap();
        assert_eq!(s.stats().decode_errors, 1);
        assert!(log.0.lock().unwrap().is_empty());
    }

    #[test]
    fn events_flush_buffered_lines_first() {
        let (mut s, log) = make(&["spoken before the change"]);
        s.feed(Source::Mic, &ONE_SEC);
        s.event(3_000, "Source changed: Headset").unwrap();
        let l = log.0.lock().unwrap().clone();
        assert_eq!(
            l,
            vec![
                "0 Me: spoken before the change",
                "3000 > Source changed: Headset"
            ]
        );
    }

    #[test]
    fn end_is_idempotent_and_blocks_further_audio() {
        let (mut s, log) = make(&["one line only"]);
        s.end(1_000).unwrap();
        s.end(2_000).unwrap();
        s.feed(Source::Mic, &ONE_SEC);
        assert_eq!(s.state(), State::Ended);
        assert!(log.0.lock().unwrap().is_empty());
    }

    #[test]
    fn writes_a_real_crash_safe_transcript() {
        use sprk_transcript::format::{Meta, NameSource, Status};
        let d = tempfile::tempdir().unwrap();
        let meta = Meta {
            title: "Sync".into(),
            date: "2026-11-19".into(),
            start: "09:00".into(),
            end: None,
            duration: None,
            status: Status::InProgress,
            sources: vec!["mic".into(), "system".into()],
            speakers: vec![],
            name_source: NameSource::Default,
            engine: "fake".into(),
            app: "0.0.1".into(),
        };
        let w = TranscriptWriter::create(d.path().join("t.md"), None, meta, None).unwrap();
        let path = w.path().to_path_buf();
        let q = Arc::new(Mutex::new(vec!["written straight to disk".to_string()]));
        let mut s = Session::new(
            Box::new(QueueEngine(q)),
            Box::new(|| Box::new(ChunkVad { seen: 0 })),
            Box::new(w),
            Config::default(),
        );
        s.feed(Source::Mic, &ONE_SEC);
        s.pause(1_000).unwrap(); // no clean shutdown needed after this
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("**Me:** written straight to disk"));
        assert!(text.contains("Transcription paused"));
    }

    #[test]
    fn captions_are_transient_and_never_reach_the_sink() {
        let (mut s, log) = make(&["first line", "second line", "in progress words"]);
        s.set_captions(true, false);
        // The test VAD closes an utterance per feed, which uses up the first two answers.
        s.feed(Source::System, &ONE_SEC);
        s.feed(Source::System, &ONE_SEC);
        let caps = s.captions(1_000);
        // The two finished utterances come back as final captions, then the live one.
        assert_eq!(caps.len(), 3);
        assert!(caps[0].is_final && caps[1].is_final);
        assert_eq!(caps[0].text, "first line");
        assert_eq!(caps[0].stable, 2);
        assert_eq!(caps[2].text, "in progress words");
        assert!(!caps[2].is_final);
        assert_eq!(caps[2].speaker, Speaker::Others);
        assert!(log.0.lock().unwrap().is_empty(), "nothing written yet");
        s.pause(2_000).unwrap();
        assert!(s.captions(10_000).is_empty(), "none while paused");
    }

    /// Closes an utterance after half a second of quiet, like the real detector
    /// (`min_silence_duration` 0.5 s), so timing tests see realistic utterance ends.
    struct QuietVad {
        buf: Vec<f32>,
        start: u64,
        seen: u64,
        quiet: u64,
    }
    impl Vad for QuietVad {
        fn accept(&mut self, s: &[f32]) -> Vec<Utterance> {
            let loud = s.iter().any(|x| x.abs() > 0.01);
            if loud && self.buf.is_empty() {
                self.start = self.seen;
            }
            self.seen += s.len() as u64;
            if loud {
                self.quiet = 0;
                self.buf.extend_from_slice(s);
            } else if !self.buf.is_empty() {
                self.quiet += s.len() as u64;
                self.buf.extend_from_slice(s);
                if self.quiet >= 8_000 {
                    self.quiet = 0;
                    return vec![Utterance {
                        start_sample: self.start,
                        samples: std::mem::take(&mut self.buf),
                    }];
                }
            }
            vec![]
        }
        fn flush(&mut self) -> Vec<Utterance> {
            vec![]
        }
        fn pending_since(&self) -> Option<u64> {
            (!self.buf.is_empty()).then_some(self.start)
        }
    }

    /// Any decode gives the same words.
    struct Words;
    impl Engine for Words {
        fn transcribe(&mut self, s: &[f32]) -> Result<Vec<AsrSeg>, AsrError> {
            Ok(vec![AsrSeg {
                start_ms: 0,
                end_ms: (s.len() as u64) * 1000 / 16_000,
                text: "i will share my screen now".into(),
            }])
        }
    }

    /// When does "Me" first reach the window? Two seconds of speech on the microphone, then
    /// quiet, read every 20 ms like the session thread. Returns (first live words, first
    /// finished wording, first written line) in ms after the speech began.
    fn me_timeline(want_me_live: bool) -> (Option<u64>, Option<u64>, Option<u64>) {
        let log = Log::default();
        let mut s = Session::new(
            Box::new(Words),
            Box::new(|| {
                Box::new(QuietVad {
                    buf: Vec::new(),
                    start: 0,
                    seen: 0,
                    quiet: 0,
                })
            }),
            Box::new(log.clone()),
            Config::default(),
        );
        s.set_captions(true, want_me_live);
        let (mut live, mut fin, mut line) = (None, None, None);
        let speech = [0.1f32; 320];
        let quiet = [0.0f32; 320];
        for step in 0..600u64 {
            let now = step * 20;
            s.feed(Source::Mic, if now < 2_000 { &speech } else { &quiet });
            s.feed(Source::System, &quiet);
            for c in s.captions(now) {
                if c.speaker == Speaker::Me {
                    if c.is_final {
                        fin.get_or_insert(now);
                    } else {
                        live.get_or_insert(now);
                    }
                }
            }
            if now % 1_000 == 0 {
                s.tick(now).unwrap();
            }
            if line.is_none() && !log.0.lock().unwrap().is_empty() {
                line = Some(now);
            }
        }
        (live, fin, line)
    }

    #[test]
    fn me_reaches_the_window_while_speaking_not_after_the_commit_delay() {
        // The overlay's old default asked for Others only: Me showed up only as a written line.
        let (live, fin, line) = me_timeline(false);
        let line = line.expect("the line is written");
        assert!(
            line >= 8_000,
            "written after the 6 s commit delay ({line} ms)"
        );
        assert_eq!(live, None, "no live words for Me when not wanted");
        // The finished wording now goes out anyway, half a second after the speech ends.
        let fin = fin.expect("final caption for Me");
        assert!(fin <= 2_600, "final Me caption at {fin} ms");
        // With Me wanted (the main window's live line), words show while still speaking.
        let (live, fin, _) = me_timeline(true);
        let live = live.expect("live Me words");
        assert!(live <= 700, "first live Me words at {live} ms");
        assert!(fin.is_some_and(|f| f <= 2_600));
        eprintln!("me timeline: live {live} ms, final {fin:?} ms, written {line} ms");
    }

    #[test]
    fn echo_path_neither_loses_nor_adds_mic_audio() {
        let (s, _log) = make(&[]);
        let mut s = s.with_echo_cancellation(true);
        for _ in 0..50 {
            s.feed(Source::Mic, &[0.01; 320]);
            s.feed(Source::System, &[0.0; 320]);
        }
        s.set_source_enabled(Source::System, false, 1_000); // flushes the canceller
        let held = 50 * 320 - s.mic.fed;
        assert_eq!(held, 0, "{held} mic samples left in the echo path");
    }

    // Stream independence (SPEC 4.2): Me is transcribed from the microphone alone and Others
    // from the system stream alone. The engine below keeps every utterance it is handed.

    /// Keeps each utterance's samples; answers with words that say which signal it heard.
    struct Witness(Arc<Mutex<Vec<Vec<f32>>>>);
    impl Engine for Witness {
        fn transcribe(&mut self, s: &[f32]) -> Result<Vec<AsrSeg>, AsrError> {
            let mut calls = self.0.lock().unwrap();
            calls.push(s.to_vec());
            let n = calls.len();
            let text = if s.iter().all(|v| *v >= 0.0) {
                format!("alpha bravo charlie {n}")
            } else if s.iter().all(|v| *v <= 0.0) {
                format!("xray yankee zulu {n}")
            } else {
                format!("mixed signal heard {n}")
            };
            Ok(vec![AsrSeg {
                start_ms: 0,
                end_ms: (s.len() as u64) * 1000 / 16_000,
                text,
            }])
        }
    }

    fn witnessed(echo: bool) -> (Session, Log, Arc<Mutex<Vec<Vec<f32>>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = Log::default();
        let s = Session::new(
            Box::new(Witness(calls.clone())),
            Box::new(|| Box::new(ChunkVad { seen: 0 })),
            Box::new(log.clone()),
            Config::default(),
        )
        .with_echo_cancellation(echo);
        (s, log, calls)
    }

    /// Speech-like test signal (band-limited noise with a syllable rhythm), different per seed.
    fn talker(n: usize, seed: u32) -> Vec<f32> {
        let mut x = seed;
        let mut lp = 0.0f32;
        (0..n)
            .map(|i| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                lp = 0.6 * lp + 0.4 * ((x >> 8) as f32 / 8_388_608.0 - 1.0);
                let t = i as f32 / 16_000.0;
                let rate = 3.0 + (seed % 7) as f32 * 0.37;
                let phrase = 0.5
                    + 0.5
                        * (std::f32::consts::TAU * (0.23 + (seed % 5) as f32 * 0.07) * t
                            + seed as f32)
                            .sin();
                let env = (0.5 + 0.5 * (std::f32::consts::TAU * rate * t + seed as f32).sin())
                    .powi(2)
                    * phrase.powi(2);
                lp * env * 0.6
            })
            .collect()
    }

    fn corr_any_lag(a: &[f32], b: &[f32], max_lag: usize) -> f32 {
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt();
        let n = a.len().min(b.len());
        (0..=max_lag.min(n / 2))
            .step_by(8)
            .flat_map(|lag| [(&a[lag..n], &b[..n - lag]), (&a[..n - lag], &b[lag..n])])
            .map(|(x, y)| {
                let dot: f32 = x.iter().zip(y).map(|(p, q)| p * q).sum();
                (dot / (rms(x) * rms(y) * x.len() as f32).max(1e-12)).abs()
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn each_stream_is_transcribed_from_its_own_audio_only() {
        // Mic samples are all positive and system samples all negative, fed in uneven,
        // interleaved pieces through one shared engine. Every utterance must hold one sign
        // only, and each stream's audio must reach the engine unchanged and in order.
        let (mut s, log, calls) = witnessed(false);
        let mic: Vec<f32> = (0..96_000)
            .map(|k| 0.05 + (k % 997) as f32 * 1e-4)
            .collect();
        let sys: Vec<f32> = (0..96_000)
            .map(|k| -0.05 - (k % 991) as f32 * 1e-4)
            .collect();
        let (mut mi, mut si, mut step) = (0, 0, 0usize);
        while mi < mic.len() || si < sys.len() {
            step += 1;
            let m = (step * 2_311 % 7_000 + 400).min(mic.len() - mi);
            let k = (step * 3_571 % 9_000 + 300).min(sys.len() - si);
            if m > 0 {
                s.feed(Source::Mic, &mic[mi..mi + m]);
            }
            if k > 0 {
                s.feed(Source::System, &sys[si..si + k]);
            }
            mi += m;
            si += k;
        }
        s.end(60_000).unwrap();
        let calls = calls.lock().unwrap();
        let (mut heard_mic, mut heard_sys) = (Vec::new(), Vec::new());
        for c in calls.iter() {
            if c.iter().all(|v| *v > 0.0) {
                heard_mic.extend_from_slice(c);
            } else if c.iter().all(|v| *v < 0.0) {
                heard_sys.extend_from_slice(c);
            } else {
                panic!("an utterance held audio from both streams");
            }
        }
        assert_eq!(heard_mic, mic, "Me audio was changed, lost or reordered");
        assert_eq!(
            heard_sys, sys,
            "Others audio was changed, lost or reordered"
        );
        let lines = log.0.lock().unwrap().clone();
        let me: Vec<_> = lines.iter().filter(|l| l.contains(" Me: ")).collect();
        let others: Vec<_> = lines.iter().filter(|l| l.contains(" Others: ")).collect();
        assert!(!me.is_empty() && !others.is_empty(), "{lines:?}");
        assert!(me.iter().all(|l| l.contains("alpha bravo")), "{me:?}");
        assert!(
            others.iter().all(|l| l.contains("xray yankee")),
            "{others:?}"
        );
        assert!(!lines.iter().any(|l| l.contains("mixed")), "{lines:?}");
    }

    #[test]
    fn with_echo_cancellation_others_is_untouched_and_a_silent_mic_writes_nothing() {
        let (mut s, log, calls) = witnessed(true);
        let sys = talker(16_000 * 12, 7);
        let chunks: Vec<&[f32]> = sys.chunks(1_600).collect();
        for c in &chunks {
            s.feed(Source::Mic, &[0.0; 1_600]);
            s.feed(Source::System, c);
        }
        s.end(60_000).unwrap();
        let calls = calls.lock().unwrap();
        // Every utterance the engine heard is a system chunk, bit for bit, in order.
        assert_eq!(calls.len(), chunks.len(), "the silent mic was transcribed");
        for (c, want) in calls.iter().zip(&chunks) {
            assert_eq!(
                c.as_slice(),
                *want,
                "system audio was changed on its way in"
            );
        }
        let lines = log.0.lock().unwrap().clone();
        assert!(!lines.iter().any(|l| l.contains(" Me: ")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains(" Others: ")), "{lines:?}");
    }

    #[test]
    fn with_echo_cancellation_me_carries_nothing_of_the_other_side() {
        // A headset: both people talk at once and nothing of the speakers reaches the mic.
        let n = 16_000 * 16;
        let me = talker(n, 4_243);
        let them = talker(n, 7);
        let (mut s, _log, calls) = witnessed(true);
        let mc: Vec<&[f32]> = me.chunks(1_600).collect();
        let sc: Vec<&[f32]> = them.chunks(1_600).collect();
        for (m, t) in mc.iter().zip(&sc) {
            s.feed(Source::Mic, m);
            s.feed(Source::System, t);
        }
        s.end(60_000).unwrap();
        // The same canceller fed the same way, outside the session: its output lines up
        // sample for sample with the mic, so it can be held against both voices.
        let mut alone = sprk_audio::echo::EchoPath::new();
        let (mut clean, mut pieces) = (Vec::new(), Vec::new());
        for (m, t) in mc.iter().zip(&sc) {
            for out in [
                {
                    alone.push_mic(m);
                    alone.take()
                },
                {
                    alone.push_reference(t);
                    alone.take()
                },
            ] {
                if !out.is_empty() {
                    clean.extend_from_slice(&out);
                    pieces.push(out);
                }
            }
        }
        let tail = alone.flush();
        clean.extend_from_slice(&tail);
        pieces.push(tail);
        let calls = calls.lock().unwrap();
        let mut rest = sc.iter().peekable();
        let mut mine = pieces.iter().filter(|p| loudest_rms(p) >= ME_SPEECH_FLOOR);
        for c in calls.iter() {
            if rest.peek().is_some_and(|t| c.as_slice() == **t) {
                rest.next(); // an Others utterance, exactly as it came in
            } else {
                // A Me utterance: exactly the canceller's output for the mic, nothing else.
                let want = mine.next().expect("more Me utterances than the mic gave");
                assert_eq!(
                    c, want,
                    "Me audio was not the canceller's output for the mic"
                );
            }
        }
        assert!(
            rest.next().is_none(),
            "some system audio did not reach the engine unchanged"
        );
        let t = 16_000 * 2..n; // after the canceller's first seconds
        let other = corr_any_lag(&clean[t.clone()], &them[t.clone()], 8_000);
        let own = corr_any_lag(&clean[t.clone()], &me[t.clone()], 8_000);
        eprintln!("Me vs Others correlation {other:.3}, Me vs own voice {own:.3}");
        assert!(
            other < 0.05,
            "the Me stream follows the other side ({other:.3})"
        );
        // Well above the other side: the canceller delays and gates a little of it.
        assert!(
            own > 0.5,
            "the Me stream is not the user's voice ({own:.3})"
        );
    }
}
