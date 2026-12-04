# SprkNotes Specification

**Status:** Draft v0.5 (v0.5: Linux dev host + Windows VM test environment, 13.4 and 3.4; v0.2: model management + extensibility, 16 and 17; v0.3: model trust tiers 16.10, audio sources 18, call context 19; v0.4: fully on-device, no Entra/Graph or external APIs, 1Password SSH signing, Teams roster reader removed) · **Owner:** Product owner · **Repo:** `SprkNotes` (public)

---

## 0. Summary

SprkNotes is a minimal Windows desktop app that transcribes the user's microphone ("Me") and the computer's audio output ("Others") at the same time, fully on-device. It writes the transcript live into a Markdown file so nothing is lost if the app crashes, removes duplicate lines caused by speaker sound bleeding into the mic, names files from the current Outlook meeting, and can hand the finished transcript to Claude or Microsoft 365 Copilot for a summary.

### Glossary

| Term | Meaning |
|---|---|
| Session | One start-to-end transcription run, producing one transcript file |
| Segment / statement | One line of transcript: a single coherent statement from one speaker |
| Me | Audio from the selected microphone |
| Others | Audio from system output (loopback) |
| Bleed | System audio played on speakers that the mic also picks up |
| Commit delay | Short hold before a segment is written to disk, so bleed checks can drop duplicates first |
| Transcription model | The speech-to-text (ASR) model. Not an LLM; it only converts speech to text |
| Model pack | A single `.sprkmodel` file (zip) holding model files plus a signed `model.json` manifest |
| Active model | The model a session uses (kept loaded between sessions, 4.6), chosen by `active.json` or admin policy |
| Audio source | An app playing sound through system output (e.g. Firefox tab, Teams), with its title and active duration |
| Merge window | How long an audio source may go silent and still count as the same continuous activity |
| Call context | Who the user is actually in a call with right now (not just who was invited) |
| Labeling mode | `named` (1:1 call: remote speaker shown by name) or `group` (3+ people or unknown: remote speakers shown as Others) |

**Wording rule:** the product says "transcribing", never "recording". Audio is never stored.

---

## 1. Goals and non-goals

### Goals
- Live, accurate English transcription of mic + system audio on Snapdragon X (Copilot+) laptops with 16 GB RAM.
- Crash-safe: loss on crash is limited to the last few seconds.
- Transcripts that read well for people and parse reliably for LLMs.
- Very small, quiet UI with a floating mini controller.
- Deployable by RMM (NinjaOne), Intune, or as a no-install zip, all from one release.
- Transcription models can be updated, rolled back and centrally managed **without an app update** (section 16).
- Built to grow: engines, exporters, calendar providers and AI handoff targets plug in through defined interfaces (section 17).
- Rich context for people and LLMs: which apps were heard (section 18) and who was actually on the call (section 19), with remote speakers named on 1:1 calls.
- Model packs are cryptographically signed and enforced by the 1.0 release (16.10).
- **No cloud dependencies:** no Entra app registration, no Microsoft Graph, no external APIs. Everything SprkNotes does runs on the device.

### Non-goals (v1)
- Storing audio of any kind.
- Identifying individual remote speakers (diarization). Labels are Me / Others only.
- Languages other than English.
- Cloud or network AI of any kind. (An on-device assistant is in scope, off by default: ADR-009. Higher-quality summaries still go through the Claude / Copilot handoff.)
- Cloud sync (handled by the Documents folder, which is OneDrive-backed).
- Auto-update (RMM handles updates).

---

## 2. Constraints

| Area | Constraint |
|---|---|
| Compliance | HIPAA. All audio and transcription processing on-device. PHI only ever lands in transcript files in the user's profile. |
| OS | Windows 11 23H2+ (AEC reference control needs build 22621+). |
| Hardware (primary) | Dell Snapdragon X, Copilot+, 16 GB RAM, ARM64. |
| Hardware (secondary) | Intel x64, 16 GB RAM, no dGPU. In scope if M1 benchmarks pass the gates in 13.3; otherwise documented as unsupported. |
| Privilege | Runs and installs at user level (no admin) for MSIX, per-user MSI and portable. |
| Network | **SprkNotes makes no outbound network connections** except app updates (ADR-011: the release list, a signed update manifest and the installer, from the configured repository, off with `UpdateMode=off`) and model downloads (ADR-005): https GETs for the model index at launch and for model packs when the user presses "Download model", verified by checksum and the import rules, switchable off by policy (`ModelDownload`, `ModelUpdateCheck`, `ModelIndexUrl`). Local-only interfaces: Outlook COM (classic Outlook) and the optional Teams local API on `localhost`. The AI handoff only launches Claude/Copilot and copies a prompt; any upload happens in those apps, by the user. |
| Outlook | Mixed classic and new Outlook. Classic: calendar read locally via COM. New Outlook has no local programming interface, so those users get naming from call context and audio sources instead (6.2). |

---

## 3. Architecture

### 3.1 Stack decision (ADR-001)

**Rust core + Tauri v2 shell + Svelte UI + sherpa-onnx speech engine.**

| Option | Verdict |
|---|---|
| **Rust + Tauri v2** (chosen) | Native-speed audio and ASR, memory safety, small binaries, open source (MIT/Apache), first-class ARM64. UI is web tech in the OS's WebView2, which is quick to iterate on. |
| Rust + Slint / egui (pure native UI) | Lighter RAM, but slower UI iteration and harder rich text scrolling. Fallback if WebView2 memory becomes a problem. |
| C# .NET + WinUI 3 | Strong Windows integration, but heavier runtime, larger footprint, Windows App SDK deployment friction. |
| Electron | Too heavy. Rejected. |

Speech engine: **sherpa-onnx** (Apache-2.0) because it supports Windows ARM64 and x64, has Rust bindings, ships VAD, and supports Qualcomm NPU (QNN) acceleration for some English models. The engine sits behind a trait so Whisper (whisper.cpp) or another engine can be swapped in.

### 3.2 Data flow

```
 Mic (WASAPI capture, AEC on, reference = default render)  ─┐
                                                            ├─> resample 16 kHz mono ─> VAD ─> ASR worker ─> segments
 System (WASAPI loopback of default render)                ─┘                                         │
                                                                                                      v
                                              Commit buffer (default 6 s): bleed dedupe, filler filter, sentence split
                                                                                                      │
                                       ┌──────────────────────────────────────────────┬───────────────┘
                                       v                                              v
                          Transcript writer (append + flush .md,               UI live pane
                          JSONL sidecar)                                      (Tauri events)
```

Threads: a capture thread reads both streams every 20 ms and hands 16 kHz frames to the session thread through an in-memory channel; the session thread runs echo removal, VAD, ASR, live captions, the commit buffer and the writer. A decode never delays reading the devices, and Pause and End first take every frame read up to that moment.

### 3.3 Repo layout

```
sprknotes/
  CLAUDE.md  SPEC.md  README.md  CHANGELOG.md  LICENSE
  Cargo.toml                # workspace; version source of truth
  crates/
    sprk-audio/             # WASAPI mic + loopback, device events, resample, AEC control, APM fallback
    sprk-asr/               # Engine trait + adapters (sherpa-onnx families), VAD
    sprk-models/            # model packs: manifest, verify, import, resolve active, rollback, smoke test
    sprk-context/           # audio source detection (section 18), call context + participants (section 19)
    sprk-pipeline/          # session orchestration, commit buffer, dedupe, speaker labels, pause/resume
    sprk-transcript/        # format model, md writer, recovery, exporters (txt, json, docx)
    sprk-calendar/          # Outlook COM provider (classic Outlook), meeting picker logic
    sprk-handoff/           # Claude + Copilot handoff, prompt templates
    sprk-config/            # user settings + HKLM/HKCU policy overrides
  app/
    src-tauri/              # Tauri app: commands, events, windows (main, mini), tray
    ui/                     # Svelte 5 + TS
  tools/
    sprkctl/                # admin CLI: model pack/verify/install/list/activate/rollback/bench/sync
  packaging/
    msix/  wix/  portable/  ninja/  intune/  models/
  scripts/
    release.ps1 (Windows VM)  bump-version.sh  bench.sh  check-terms.sh  winvm.sh
  docs/adr/
  tests/fixtures/           # synthetic / public-domain audio only
```

### 3.4 Platform seam (testability on a Linux dev host)
- Every Windows-specific API is wrapped behind a trait in its crate, with a `cfg(windows)` implementation and an in-memory fake (`AudioCapture`, `EchoCanceller`, `CalendarProvider`, `WindowEnumerator`, `MediaSessionSource`, `TeamsLocalApi`, `PolicyStore`, `SecretStore`).
- Portable logic (pipeline, commit buffer, dedupe, transcript writer, recovery, naming chain, labeling modes, audio-source timing, model resolver and verification) compiles and is fully tested on Linux using the fakes and recorded event scripts.
- The whole workspace must cross-compile for `x86_64-pc-windows-msvc` and `aarch64-pc-windows-msvc` from Linux (`cargo-xwin`). Packaging (WiX MSI, MSIX) runs only on Windows.

---

## 4. Audio and transcription pipeline

### 4.1 Capture
- **Mic:** WASAPI shared-mode capture on the user-selected input (default: system default communications device, else the console default).
- **System:** WASAPI loopback on the user-selected output (default: the default *communications* render device, where call audio plays, else the console default). Follow default-device changes (headset plugged in, Bluetooth connects) without stopping the session.
- Either source can be toggled off, before or during a session; a source turned off before Start stays off when the session begins. Labels: mic = **Me**, loopback = **Others**, or the remote person's name on a confirmed 1:1 call (section 19).
- The two streams are never mixed: each has its own VAD and utterance queue, and the label comes from the stream. The devices in use are written to the transcript as event lines ("Microphone: ...", "Others audio: ...") at the start and whenever they change (ADR-014).
- Convert to 16 kHz mono f32 in the pipeline, low-pass filtered first (Kaiser-windowed sinc, pass band to 7 kHz, at least 60 dB down from 8 kHz) so sound above 8 kHz does not fold into the speech band. WAV input in `sprkctl` uses the same filter. Audio stays in in-memory ring buffers only.

### 4.2 Bleed removal (three layers)
1. **Windows AEC:** open the mic stream as a communications stream; if `IAcousticEchoCancellationControl` is available, set the render endpoint being looped back as the AEC reference.
2. **Software AEC:** run WebRTC AEC3 (pure Rust port, echo canceller only) on the mic using the loopback stream as the far-end reference (ADR-013). Both streams are kept on the wall clock: a loopback stream that delivers nothing while silent is padded with silence, and when audio returns each device packet is placed by the time it arrived (not when the app got round to reading it), so the two streams stay lined up across silences and busy moments. The speaker audio of a moment is handed to the canceller before the microphone audio of that moment, and the canceller restarts when a capture device changes. Behind the canceller, mic sound that is not clearly louder (about 8 dB) than the bleed the speakers are expected to cause is muted, and sound that still follows the speakers' loudness pattern is muted too. No level setting is exposed: the expected bleed level is learned from the session.
3. **Transcript dedupe (always on):** in the commit buffer, drop a Me segment when an Others segment overlaps it in time (±2 s) and normalized text similarity is ≥ 0.6 (token-level ratio; threshold configurable), or when 80% of its words (4 or more) appear in order in the Others speech around it, or when a 2 or 3 word Me segment is the same words in a row as an Others segment at about the same moment (within 0.8 s of where those words fall in it), or when a Me segment of 1 to 3 words made only of filler and discourse words ("so", "okay", "yeah", "um" and the like) starts while an Others segment is being spoken (from 0.5 s before its start until its end). Prefer the Others version. A Me line already shown live and then dropped here is taken back from the live view.
- **Stream independence:** Me is built from the microphone alone and Others from the system stream alone. Each source has its own device stream, resampler, voice detector, caption lane and decode (the shared speech model starts a fresh decode for every utterance, so nothing carries from one stream to the other). The system stream is never changed by the microphone. The only places the two meet only ever take sound or lines away from Me: the canceller (layer 2) uses the speakers as a reference to remove sound from the mic, and its output can never be louder than what the mic heard (a silent mic gives a silent Me stream); dedupe (layer 3) drops Me lines only. Automated tests feed two different signals and check this on every build: each stream reaches the speech model sample for sample, and with the canceller on, Others is untouched and Me carries nothing of the other side.
- **Headset detection:** if the render endpoint form factor is headphones/headset, layers 1 and 2 may be skipped; layer 3 stays on.
- **Known limitation:** people speaking in the same room as the user are labeled Me.

### 4.3 Segmentation and ASR
- VAD (Silero or TEN-VAD via sherpa-onnx) splits each stream into utterances. A microphone utterance whose loudest 20 ms stays below about -48 dBFS (RMS 0.004) is not decoded: a muted microphone still delivers near-silence, the detector can fire on it, and a speech model given it makes up a short word. Only the count is kept. Each utterance is cut with up to 1 s of lead-in (never into the previous utterance) and 0.3 s of tail (taken from the confirmed silence after it), so first and last words are not clipped.
- Each utterance is decoded by the **active transcription model** (section 16), an offline English model with punctuation and casing. The app never hard-codes a model; it loads whatever the resolver selects. Candidates to benchmark in M1: **Parakeet TDT 0.6B (int8)**, **Whisper small.en / base.en**, plus a streaming model for partials if needed.
- **Partials (optional, default on if budget allows):** re-decode the in-progress utterance about every 0.8 s and show it in muted text at the bottom of the live pane. Partials are never written to disk.
- **Statement rules:**
  - One line = one coherent statement from one speaker.
  - Utterances over ~40 words are split at sentence boundaries.
  - Standalone fillers ("um", "uh", "mm-hmm") are dropped by default (setting).
  - Consecutive short fragments from the same speaker within 1 s are merged.
- **NPU acceleration (v1.1):** evaluate sherpa-onnx QNN models on Snapdragon. CPU int8 is the v1 baseline.

### 4.3a Custom words (ADR-017)
- Settings has a **Custom words** box: one word or phrase per line (names, medicines, product names). Entries are cleaned (letters, digits, spaces, `'`, `-` and `.` kept; at most 4 words and 64 characters each; duplicates ignoring case dropped; at most 500). The admin policy `CustomWords` (multi-string) adds entries; both lists apply, the admin's first, and the admin list never locks or replaces the person's own. The list in force is read at session start; a change applies from the next session.
- **Word hints (engine layer).** At session start the list is offered to the engine (`Engine::bias_toward`). The sherpa-onnx transducer adapter takes it only when the model pack declares the optional `bpe_vocab` file (16.5): it builds a recognizer with modified beam search (`max_active_paths` 4, `hotwords_score` 1.5, `modeling_unit` bpe) and passes the hints to every stream from memory, never as a file. With an empty list, no `bpe_vocab`, or a recognizer that cannot be built, decoding stays plain greedy search, unchanged. The current Parakeet TDT 0.6B v2 pack has no `bpe_vocab`, so this layer is off with it today. Whisper takes no hints.
- **Spelling fixes (text layer, what ships with the current pack).** Whenever the list is not empty, every decoded text (committed lines, the live line, captions) goes through a corrector that rewrites near misses to the listed spelling: case and punctuation are ignored when comparing; a loose match needs an entry of 5 or more letters, the same first letter and at most 1 differing letter (2 from 10 letters up), word for word; words run together or split apart ("north star" for "Northstar") match only exactly and only for entries of 4 or more letters; words with digits and common English words are never changed loosely; a word that differs only in capitals stays as heard; capitals follow the entry when it has any, otherwise the heard first letter; a possessive 's is kept; punctuation between words stops a multi-word match.
- Settings says what the last session did, as counts only: how many words were in force and whether the model took them as hints. The words are PHI-grade: never logged, never in an error. The person's list is kept in `settings.json` (`customWords`).

### 4.4 Commit buffer
- Finalized segments wait **6 s** (configurable 3 to 15 s) for dedupe and merge, then commit in timestamp order. A segment that is ready waits for any segment that started before it and is not ready yet (a short line inside a longer, earlier one from the other stream), up to 20 s more, so lines are written in start order.
- Finished lines shown in the live view before they commit carry the time their utterance began.
- On pause, end, or panic: flush the buffer immediately.

### 4.4a Live captions

Live captions (ADR-006) show speech in progress in the overlay. They are transient: never written to the transcript, logged or stored, and the committed lines (4.4) are unchanged. The last 10 s of audio per wanted source is re-decoded about every 0.7 s (Others by default; Me when the overlay shows both speakers or the main window's live line is on); the lane that has waited longest decodes first, the decode interval backs off when slow, and captions switch themselves off if the engine cannot keep up. The finished wording of each utterance (the final caption, ADR-007) is sent for both speakers whenever captions are on, since its decode already ran for the transcript; each window filters by its own speaker choice. Default off until the overlay's captions toggle or the live line turns them on.

### 4.5 Pause / resume / end
- **Pause:** capture stops, buffer flushes, a pause event line is written.
- **Resume:** capture restarts, a resume event line is written. Timestamps are wall-clock elapsed since start, so gaps stay visible.
- **End:** flush, finalize file (6.3), show the name/save confirmation.

### 4.6 Session start (Instant Start)
- **Warm model:** the active transcription model is loaded in the background at launch (after the speed check, 16.8a, when one is due), when the main window is shown again, when "Start a transcript?" (8.3a) shows, and after a model download. It stays loaded between sessions and every session uses that one engine (one session runs at a time). It is loaded again only when the resolver's choice (16.4) or the speed check's thread count changes, or after a decode panicked. Never during a session: a change found then waits for the next Start.
- **Start is instant:** Start creates the file (6.3), opens the devices and begins capture at once. The voice activity pack is checked at Start, so a missing one still stops Start with its reason. If the warm model is ready, decoding starts at once.
- **Start before the model is ready** (right after launch, or the model changed): the model is loaded now and capture runs meanwhile. Everything captured waits **in memory only**, in order, with Pause, Resume, source changes, marks and notes; when the model arrives it is decoded as if just heard, so no words are lost and lines keep their real times. The source meters move while waiting. End while waiting waits for the model, then decodes and finalizes as usual. A load that fails (or takes over 5 minutes) closes the file with "Transcription stopped: the transcription model did not load" and a notice; nothing could be transcribed. A model that loads by falling back to another one (16.4) is written into the front matter at End.
- **Memory:** keeping the model loaded costs its RAM while SprkNotes runs, also when idle (about 1 GB for the default Parakeet model). That is the price of an instant Start; there is no setting for it. The speed check loads a second copy for a few seconds.

---

## 5. Transcript format (`sprknotes-transcript/1`)

### 5.1 Markdown (default, source of truth)

```markdown
---
format: sprknotes-transcript/1
title: "Weekly IT Sync"
date: 2026-11-18
start: "2026-11-18T13:00:04-06:00"
end: "2026-11-18T13:42:15-06:00"
duration: "00:42:11"
status: complete            # in-progress | complete | interrupted
sources: [mic, system]
speakers: [Me, Sam Sample, Others]
name_source: calendar           # calendar | call | audio-source | default | user
meeting:
  subject: "Weekly IT Sync"
  platform: teams               # teams | zoom | other | none
  organizer: "Alex Example"
  invitees: ["Sam Sample", "Jordan Test"]
  location: "Microsoft Teams Meeting"
  scheduled: "13:00 to 13:45"
call:
  provider: teams
  participants:                 # identified 1:1 participants, from call context (section 19)
    - { name: "Sam Sample", joined: "00:00:00", left: "00:42:11" }
  group_periods:                # times the call had 3+ people (others not identified)
    - { start: "00:20:05", end: "00:31:40" }
audio_sources:                  # apps heard through system audio (section 18)
  - { app: "Microsoft Teams", title: "Weekly IT Sync | Microsoft Teams", start: "00:00:02", end: "00:42:09", duration: "00:42:07" }
  - { app: "Firefox", title: "Group rules overview - YouTube", start: "00:22:10", end: "00:25:40", duration: "00:03:30" }
engine: "parakeet-tdt-0.6b-int8"
app: "SprkNotes 0.1.0"
---

# Weekly IT Sync
**Wed, Nov 18, 2026 · 1:00 PM to 1:42 PM · 42 min · Me + Sam Sample (group call 00:20 to 00:31)**

## Meeting context
**Organizer:** Alex Example
**Invitees:** Sam Sample, Jordan Test
**Agenda (from Outlook):**
> Review group rule changes.
> Plan the next pilot.

## Participants
| Name | Joined | Left |
|---|---|---|
| Sam Sample | 00:00:00 | 00:42:11 |

**Group call:** 00:20:05 to 00:31:40 (additional participants not identified)

## Audio sources
| App | Title | Start | End | Duration |
|---|---|---|---|---|
| Microsoft Teams | Weekly IT Sync \| Microsoft Teams | 00:00:02 | 00:42:09 | 42:07 |
| Firefox | Group rules overview - YouTube | 00:22:10 | 00:25:40 | 3:30 |

## Transcript

- `00:00:04` **Sam Sample:** Let's get started with the group rule changes.
- `00:00:09` **Sam Sample:** Did the new rule go out this morning?

- `00:00:12` **Me:** It did, and the first sync finished without errors.

> `00:14:02` Transcription paused
> `00:16:40` Transcription resumed

- `00:16:43` **Sam Sample:** Great, next topic is the pilot.

> `00:20:05` Call became a group call: remote speakers labeled Others
- `00:20:12` **Others:** Hi both, sorry I'm late.

> `00:22:10` Audio source started: Firefox "Group rules overview - YouTube"
> `00:25:40` Audio source ended: Firefox "Group rules overview - YouTube" (3:30)

> `00:31:40` Back to 1:1 with Sam Sample: remote speaker labeled Sam Sample
- `00:31:45` **Sam Sample:** Okay, back to the pilot.

> `00:33:10` Mark
> `00:33:25` Note: Send Sam the rollout checklist
```

**Grammar (parsers rely on this):**
- Statement line: `- \`HH:MM:SS\` **<Speaker>:** <text>` (one statement, one line, no line breaks inside). Speaker is `Me`, `Others`, or a participant display name (section 19).
- Event line: `> \`HH:MM:SS\` <event text>`. Event types: paused, resumed, interrupted, source changed, call started/ended, labeling mode changed (1:1 / group), audio source started/ended, mark, note.
- Mark and note (added by the user during a session, 8.1): a mark is the event text `Mark` exactly; a note is `Note: <text>`, one line, trimmed, at most 500 characters (longer notes are cut). They are ordinary event lines (and `{"event":true,...}` sidecar entries), so older readers show them as events, they never feed the Participants or Audio sources sections, and the summary prompt (9.3) and Ask Sprk read them with the rest of the transcript. Statements already committed are written first, so a mark follows what was on screen when it was pressed.
- A blank line is inserted when the speaker changes (readability; parsers ignore blank lines).
- Front matter is YAML. `format` is versioned; any breaking change bumps it. The `call`, `audio_sources` and `name_source` fields and the Participants / Audio sources sections are additive in format 1.
- Meeting context section appears only if the user accepted it (7.3). Participants and Audio sources sections are written at finalization (6.3) from the events already in the file, so a crash loses none of that data.

### 5.2 Other exports
| Format | Content |
|---|---|
| `.txt` | Header block, then `[HH:MM:SS] Speaker: text` lines |
| `.json` | `{ format, meta{...}, meeting{...}, segments[{id, start_ms, end_ms, speaker, source, text}], events[{t_ms, type}] }` |
| `.docx` | Title, meta table, meeting context, transcript with timestamp + bold speaker per paragraph |

Exports are generated on demand from the `.md` file plus the JSONL sidecar.

---

## 6. Files, naming and crash safety

### 6.1 Location
- Root: `%USERPROFILE%\Documents\SprkNotes\` resolved with the Known Folder API (`FOLDERID_Documents`) so OneDrive folder redirection is respected.
- Transcripts: `...\SprkNotes\Transcripts\` (user subfolders allowed).
- Sidecars: `...\SprkNotes\Transcripts\.sprknotes\<session-id>.jsonl` (hidden).
- Root is configurable by the user and overridable by admin policy (10.2). Order: admin policy `TranscriptsRoot`, then the user's choice (Settings, kept in `settings.json`), then an installer starting value (`DEFAULTS="TranscriptsRoot=..."`), then the Documents folder above. Any of them may use `%USERPROFILE%`, `%OneDrive%` and other environment variables; they are stored as written and expanded for the person running the app, so one admin value gives everyone their own folder. A value that still holds an unknown `%NAME%` or is not a full path is skipped. Choosing a folder in Settings creates it at once, so a typo shows there. A session keeps the folder it started in.

### 6.2 Naming
- Pattern: `YYYY-MM-DD HHmm <Title>.md`.
- **Title fallback chain** (first match wins; recorded as `name_source`):
  1. **Calendar:** matched meeting subject (Outlook, Teams or Zoom meetings on the Exchange calendar, section 7).
  2. **Call:** live call context (section 19): 1:1 call -> `Meeting with <Name>`; group call -> the Teams call window title.
  3. **Audio source:** the longest audio source detected so far (section 18), e.g. `Group rules overview - YouTube`.
  4. **Assistant:** at End, when nothing above named the transcript and the assistant's Suggest a title feature is on, the on-device assistant writes a short title from what was said (`name_source: assistant`). It runs after the file is finalized, never delays End, and is skipped silently when the assistant is off, has no model or memory, or too little was said.
  5. **Default:** `Transcript`.
- Lower-priority names are provisional: a better source found while transcribing replaces them, and the file gets the best name at End (the file keeps its start-time prefix). The live name field shows what was found as a hint until the user types one. **A name the user typed always wins** and stops automatic renaming (`name_source: user`).
- **Stop looking once named:** the calendar is asked at Start and every 5 minutes, and Teams windows are read at the call poll rate (19.3), only while no better name is set. A calendar match, or a name typed by the user, ends the search; a continued transcript is never renamed.
- Sanitize Windows-invalid characters, trim to 120 characters, add ` (2)` on collision.
- The name is editable in the main window at any time during the session. Renaming moves the open file atomically (file opened with `FILE_SHARE_DELETE`).

### 6.3 Write strategy
- **Start:** create the file with front matter (`status: in-progress`), heading, optional meeting context, and `## Transcript`. This happens at once, also while the model is still loading (4.6).
- **During:** each committed segment is appended and flushed (`FlushFileBuffers`). Same for the JSONL sidecar.
- **End:** rewrite front matter (end, duration, `status: complete`) by writing a temp file and atomically replacing (`ReplaceFileW`). This is the only time the file is rewritten.
- **Max loss on crash:** the commit delay plus the in-progress utterance (target ≤ 10 s).

### 6.4 Recovery
- On launch, scan for `status: in-progress` files not owned by a live session.
- Prompt once: "SprkNotes closed unexpectedly. The transcript up to that point was saved." Options: **Open**, **Mark finished**.
- Marking finished appends `> \`HH:MM:SS\` Transcription interrupted` and sets `status: interrupted`.

### 6.5 Crash dumps
- Disable full/heap Windows Error Reporting dumps for the app (memory may hold audio or text). Panics log a redacted message only.

### 6.6 Retention (keep transcripts for)
- Settings, **Keep transcripts for**: Forever (default), 30 days, 90 days or 1 year. Kept in the app's `settings.json` (10.1). Admin policy `TranscriptRetentionDays` (10.2) sets and locks it: any whole number of days up to 3650, `0` meaning forever; it can also be an installer starting value. Order: policy, then the person's choice, then the starting value, then Forever.
- When the app starts (about 20 s in, once the window is up) and once a day while it runs (the wall clock is checked every 10 minutes, so a PC that slept still gets its daily pass), every transcript under the transcripts root whose age is past the setting is removed with its sidecar: to the Recycle Bin when it can take the file, otherwise deleted for good, without a prompt (the background pass has no one to ask). Summaries and exports next to it stay, as with a Library delete.
- Age counts in whole local days from the day the transcript last ended (`end`, so a continued transcript counts from its newest session), else the day it started, else its `date`. With 30 days, a transcript that ended on the 1st is kept through the 31st. One without a readable date, or dated in the future, is kept.
- Never touched: the running session's file (the session lock is held for the whole pass, so no session can start on or continue a transcript while it is being removed), the transcript open in the Library, and any transcript still marked `status: in-progress` (being written, or waiting for crash recovery, 6.4).
- A change in Settings applies at the next start or daily pass, never at once, so a slip of the mouse can be put back first. After a pass that removed something the window shows one notice with the count; no names, titles or paths are logged or shown.

---

## 7. Calendar and meeting integration: Outlook, Teams, Zoom (optional, on by default)

Scheduled Teams and Zoom meetings live on the user's Outlook calendar, so one local calendar integration covers all three. It is on by default and silent when classic Outlook is not there; `CalendarProvider=off` turns it off. Live call context (including unscheduled Teams calls) is section 19. **No Entra app, no Graph, no network calls.**

### 7.1 Provider: classic Outlook via COM (local only)
- `Outlook.Application > GetNamespace("MAPI") > GetDefaultFolder(olFolderCalendar)`, `Items.IncludeRecurrences = true`, sorted by `[Start]`, `Restrict` to the window now-12 h to now+15 min.
- Fields: `Subject`, `Start`, `End`, `Organizer`, `Recipients` (required/optional), `Location`, `Body`, `MeetingStatus` (skip cancelled), `AllDayEvent`, `BusyStatus` (skip free).
- Reads the locally cached Exchange calendar; works offline. Only used if classic Outlook is installed with a profile. Never launches Outlook UI; if Outlook is not running, COM starts it hidden, and SprkNotes releases it afterward.
- **Platform detection:** a `teams.microsoft.com` join link in Location/Body -> Teams; `zoom.us` -> Zoom; otherwise other/none. Stored as `meeting.platform`.
- **New Outlook:** has no COM or local API, so the provider reports "unavailable" silently and the naming chain (6.2) falls through to call context and audio sources.
- Setting: `calendar.provider = com | off`. Kept behind the `CalendarProvider` trait (17.2) so another local source can be added later.
- The Outlook object-model security prompt does not appear when Windows Defender (or another registered antivirus) is current; if it ever appears, the provider backs off and reports unavailable.

### 7.2 Meeting selection (on Start)
1. Skip cancelled, all-day and "free" events.
2. Prefer the meeting in progress (most recent start). Otherwise the soonest one starting within 15 minutes.
3. If several match, the name field shows a small dropdown to pick one.
4. No match: fall through the title chain in 6.2 (call context, then audio source, then `Transcript`).
5. Calendar matching runs at Start and again every 5 minutes while transcribing, so a meeting that begins mid-session can still be offered (never auto-renames a user-typed name).

### 7.3 Meeting context prompt
- When a meeting is matched, show a non-blocking banner: "Add meeting details from Outlook to this transcript?" **Add** / **Skip** (+ "Always" / "Never" options in settings).
- Accepted details: subject, organizer, invitees, location, scheduled time, full body (as text).
- If answered after the file started, the context is inserted at finalization (6.3).

---

## 8. User interface

**Principle:** one main window, one floating mini controller, nothing else visible. Neutral, quiet, light and dark following Windows theme.

### 8.1 Main window
- **Top bar:** editable session name, source buttons (small icon buttons: microphone **Me**, speaker **Others**, struck through when off). Clicking one opens a menu: System default, each device found now (a saved device that is unplugged stays listed as not connected), and Turn off / Turn on. Picking a device turns that source on. The device choice is the same one as Settings. Which sources are on is remembered across launches (both on at first run). While transcribing, each button that is on shows a small waveform: one smooth line whose swell follows the voice, tapering at both ends. There is one style and no setting for it (Nine bars was retired in 0.2.0-alpha.13; see docs/archive/nine-bars.md). It is drawn on a small canvas at whole device pixels. It shows the peak input level about twenty times a second, on a loudness scale from -60 dBFS to full scale, measured before echo removal so a muted or wrong device reads flat. Levels below about -39 dBFS count as silence, so dead air settles into a flat line. The window hears a level only when it changes, so the meter keeps the newest level and eases toward it on display frames (quick rise, gentler fall) until the line is flat, then stops drawing; a silence that repeats the same 0 still settles. With reduced motion it updates twenty times a second without easing and the line does not drift. Only the number reaches the window; no audio is kept or logged. Each button is a pill with its icon, its name (**Me** or **Others**) and the meter, the same look as the pop-out's Focus view. While a session runs, a status chip beside the name shows the status light, **Listening** or **Paused**, and the time transcribed so far (12:41, or 1:02:03 past an hour; it stops while paused and carries on from the last line's time when a transcript is continued).
- **Controls:** Start · Pause/Resume · End. Context-aware (only valid actions enabled).
- **Marks and notes:** while a session runs (transcribing or paused), a slim bar along the bottom of the live pane has **Mark** (also Ctrl+M while the window has focus; a held key counts once) and a note box (Enter, or **Save** once something is typed, saves it; the box is kept if saving fails). Each is written to the transcript at once as a timestamped line (5.1) and shown in the live pane and the Library view so it stands out: a mark as a chip in the middle of the conversation, a note as a dashed card. Not in the overlay, and not a system-wide shortcut (8.6).
  - **Naming a mark, marking an earlier line:** the transcript is only ever added to, so a mark's name is saved as a note that names its time: `Mark 00:12:41: Driver swap`. The live pane and the Library show that name on the mark (in the live pane, the pencil on a mark names or renames it; the newest name wins) and not as a separate note. A line said earlier is marked the same way, with a note that names the line's time and its first eight words (`Mark 00:04:10: Others: Welcome to the intake call.`).
  - **Annotations:** a mark or note about one line belongs to that line, not to the moment it was typed. **Mark this line** and **Add a note about this line** (a note that starts `About 00:12:41: `, the time of the line it is about) are shown nested under that line's bubble, flagged **Annotation** with **Mark** or **Note**, and never as an entry of their own in the conversation. The line keeps a mark outline. A line mark shows no name until the person gives it one (its first name only repeats the line); the pencil names it. A note annotation shows its words and the time it was typed. Several annotations on one line stack in the order they were added. The Library view nests them the same way. In the file they stay ordinary note lines at the time they were typed (the transcript is only ever added to); a note whose time matches no line shows as a plain note. Find searches annotations too.
  - **Marks list:** once there is a mark, the pane's toolbar has **Marks** with a count. It opens a list beside the transcript (over it in a narrow window) of every mark in time order with its time and name ("Unnamed mark" until named, "Marked line" for a line mark with no name yet). Under each name is the line it is about, with the speaker: the marked line for a line mark, or the line being said when **Mark** or Ctrl+M was pressed (the latest line that started at or before the mark). Clicking one scrolls to it and highlights it briefly, which turns follow mode off (8.2); while a session runs, each has a pencil to name it.
- **Live pane:** the transcript reads as a conversation. Each line is a bubble: Others on the left on an orange tint, Me on the right on a blue tint. A speaker's name shows once per turn, above the first bubble of a run of lines from that speaker; a mark, note or event ends the turn. Bubbles stop at about 42 characters' widths and the column at 52rem, so lines stay an easy reading length on a wide window. Events (paused, continued) are a short divider in the middle.
  - **Times:** every line shows its time (00:12:41) beside its bubble. **Message times** in Settings (8.5) picks **On hover** (default: the time appears when the pointer is over the line) or **Always**. Sentences that settled but are not written yet show the time their speech began, or the session time when they settled, so no line is ever without a time.
  - **Line actions:** hovering a written line shows small buttons beside it: **Copy line** (puts the line's words on the clipboard), and while a session runs **Mark this line** and **Add a note about this line** (starts the note box with `About 00:12:41: `); both land under the line as annotations (see above).
  - **Toolbar** above the pane: **Find** (Ctrl+F), **−** and **+** for the text size (remembered), the **Live line** toggle (also in Settings, on by default) and **Marks** (above).
  - **Find:** Ctrl+F (while the window shows the live transcript) or **Find** opens a bar under the toolbar. It searches what the window shows (lines, settled sentences, notes, mark names and events), ignoring case and extra spaces, highlights every match and jumps to the newest. Enter goes to the next older match and Shift+Enter to the next newer one (both wrap); the bar says "2 of 5" or "No matches". Jumping turns follow mode off (8.2); Esc closes the bar. Nothing typed into Find is kept or logged.
- **Live line:** while transcribing, the newest words appear as the last bubble of the live pane, growing word by word. It has a dashed outline in the speaker's colour and "speaking" with a pulsing dot beside the name (no red "live" tag), and the caret takes the speaker's colour. Words the engine is unsure of (after `stable`) are muted with a dotted underline; words that change are briefly tinted; when the committed line arrives it replaces the live line. Both speakers, whatever the pop-out shows (Me's live words make Me as quick as Others; before, Me waited for the commit delay). Each speaker has a live row of their own: when two people talk at once, both rows grow side by side (the one who started first on top) instead of one row switching between them. The live line is display only: the saved transcript contains committed lines only, and partial text is never written to disk or logged.
- **Footer:** Library, Settings, Summarize (document icon; hands the newest transcript to Claude or Copilot, 9; greyed with a tooltip saying why when there is nothing to summarize), and Ask Sprk only while the assistant and its Ask feature are on (hidden otherwise).

### 8.2 Live pane scrolling (must feel calm)
- **Follow mode** is on when the user is within 48 px of the bottom. New lines keep the view pinned to the bottom smoothly.
- Scrolling up turns follow mode **off**. New lines must not move the user's view (use scroll anchoring; partial-line updates happen below the viewport).
- While off, show a floating **"Return to live"** pill with a count of new lines. Clicking it smooth-scrolls to the bottom and turns follow mode back on. Keyboard: `End`.
- Long sessions use list virtualization to stay smooth (target 5,000+ lines).

### 8.3 Floating overlay
- Appears when the main window is minimized or closed to the tray while a session is running (transcribing or paused), and can be pinned on via setting. Once shown it stays until the main window returns, so Pause, Stop and Start never close it.
- Small, always-on-top, draggable (grip handle); remembers position per monitor. Dark by default; light when the app's Appearance setting is Light.
- **Always visible, never moving:** grip, status light (no text), elapsed time, captions toggle. These keep their position in every state; everything else grows to the right and below them.
- **On hover (or keyboard focus):** icon-only buttons with plain tooltips: Start or Pause or Resume, Stop, Open SprkNotes.
- **Live captions:** the captions toggle opens a fixed-height caption bar under the overlay (about 3 lines, newest at the bottom, the line being spoken in full colour). Default shows Others only; Settings can add Me. Captions are partials (see 4.3 partials), never written to disk or logged.
- No text says "recording". Tooltip example: "SprkNotes is transcribing".
- Close hides the main window to the system tray and the session keeps running; if the desktop has no tray, Close minimizes instead. The tray icon mirrors state with the same actions. On Linux the app runs through XWayland by default so the overlay can be positioned and stay on top (set `SPRKNOTES_WAYLAND=1` to opt out).
- Optional global hotkeys: start/pause and open app (configurable, off by default).

### 8.3a Offer to start when another app uses the microphone
- While SprkNotes is in the background (main window minimized or closed to the tray) and no session is running, it checks every 2 s whether another app holds a microphone, using the per-user Windows microphone privacy data (`CapabilityAccessManager\ConsentStore\microphone`, the data behind the taskbar microphone icon). Read-only; SprkNotes' own entries are skipped, and an entry that started more than 12 hours ago with no stop is treated as stale.
- After 5 s of continuous use the overlay appears with "<App> is using your microphone. Start a transcript?" (two or three apps are listed by name) and three buttons: **Start** (begins a session; the overlay stays as its controller), **Dismiss**, and **Don't ask for <App>** ("these apps" for more than one).
- An app is known by its privacy-data entry: the package family for a Store app, the file name of the executable for any other (its folder holds user and version names, so it is dropped). Its shown name comes from that id (`Microsoft.Teams_8wekyb3d8bbwe` reads "Microsoft Teams", `Zoom.exe` reads "Zoom").
- One question per hold: answered or dismissed, it is not asked again until the other app lets go of the microphone. A hold during which a session ran counts as answered. The question is taken down if the other app lets go first, a session starts, or the main window comes back.
- **Don't ask for <App>** adds the app to a skip list; an app on it never starts the 5 s count. Settings has a switch, **When another app uses the microphone** (on by default), that turns the question off altogether, and lists the skipped apps by name with **Ask again** for each. Both are kept in the app's settings on this PC, so they last across restarts. Turning the switch off, or skipping the apps a question is about, takes that question down.
- App ids and names are kept in memory while the question is up; only the skip list the user builds is stored. They are never logged.

### 8.4 Library
- List of transcripts (newest first): name, date, duration, folder. Search by name and full text.
- Folder tree for user subfolders: create, rename, move transcripts (drag or menu). **Open in File Explorer** opens the folder being shown.
- Each list item has a **⋯** menu: Open, Continue transcribing, Rename, Move to folder, Show in File Explorer, Summarize, Delete (with confirm). Rename, Move and Delete work in place under the item.
- **Continue transcribing** (also on the open transcript) starts a session that appends to that file: its status goes back to in progress, a "Transcription continued" line marks the restart, and new times carry on from one second after the last line, so the file reads as one timeline. Refused while a session runs.
- Transcript view: rendered Markdown, **View in folder** (`explorer /select,`), **Export** (md, txt, docx, json), **Rename**, **Summarize with Claude**, **Summarize with Copilot**, **Delete** (to Recycle Bin, with confirm).
- Rename changes the title in the front matter (`name_source: user`) and the file name; the `YYYY-MM-DD HHmm ` prefix stays and a clash gets a number. Move and rename take the sidecar along. Delete moves the transcript and its sidecar to the Recycle Bin; summaries and exports next to it stay. The running session's transcript, and the folder it is in, can't be renamed, moved or deleted until End. Folder names may not start with a dot, contain `\ / : < > " | ? *` or lead outside the transcripts root.

### 8.5 Settings (keep short)
- Save transcripts to: the folder (6.1), typed with variables allowed, with **Save**, **Use default** and **Open**. Read-only with "Set by your organization." when policy sets it.
- Custom words (4.3a): one word or phrase per line, with **Save**; words the organization added are listed under it, read-only, and a note says what the last session did with the list.
- Audio: mic device and output device (lists of devices; "System default" follows the headset, an unplugged pick falls back to the default), Others on/off, filler removal, commit delay (advanced).
- Outlook: provider, context prompt behavior (Ask / Always / Never).
- Context: detect audio sources (on/off, merge window), Teams call context (on/off, poll interval), name 1:1 speakers (on/off), excluded apps/title patterns.
- Files: transcripts root, default export format.
- Keep transcripts for: Forever (default), 30 days, 90 days or 1 year (6.6). Read-only with a quiet line ("Your organization keeps transcripts for 90 days.") when policy sets it.
- AI handoff: show Claude button, show Copilot button, edit prompt template.
- Models (16.7): active model, installed models, Import, Switch, Roll back. Locked with a "Managed by your organization" note when policy pins a model. Under the transcription model, a read-only speed line ("Speed: 3.2x real time on 4 threads") with **Check again** (16.8a).
- Appearance: System, Light or Dark (the overlay stays dark unless Light is chosen).
- Throwback Mode: off (default) or on. It swaps only the app icon in the tray and on the window to the first (starburst) icon; fonts, colors, sizes and spacing stay the same, so the window does not move.
- Live captions: on or off, and Others only (default) or Others and Me in the pop-out. The transcript window's live line always shows both.
- Message times: when each line's time shows in the transcript window, **On hover** (default) or **Always** (8.1). A window preference only; not an administrator setting.
- Startup: launch at sign-in, start minimized to tray.
- When another app uses the microphone: on (default) or off, and the apps skipped with **Don't ask**, each with **Ask again** (8.3a).
- Keyboard shortcut: off (default) or on, and its keys (8.6).

### 8.6 Keyboard shortcut
- One system-wide key combination, off by default. Settings turns it on and sets the keys (default Ctrl+Alt+S): click the keys, press the new combination, Esc cancels.
- A press starts a transcript when none runs (the same as the tray's Start), pauses a running one and resumes a paused one. Presses less than 0.75 s apart count once; holding the keys does not repeat.
- A combination needs Ctrl, Alt or Win with a letter, a digit, F1 to F24 or Space, so it never takes a key typed on its own or with Shift.
- Windows registers it (RegisterHotKey); if another app holds the combination, Settings says so and asks for other keys, and nothing else changes. It is kept in the app's settings and set again at each launch. Other platforms do not offer it.
- Ctrl+M (drop a mark, 8.1) is a window shortcut, not a system-wide one: it works only while the main window has focus, shows the live transcript (not Library or Settings) and a session runs.
- Ctrl+F (Find in the live transcript, 8.1) is a window shortcut too: it works only while the main window has focus and shows the live transcript.

---

## 9. AI handoff

SprkNotes itself makes no network call here: it only opens the Claude or Copilot app with a prompt and the file. Sending the transcript to the cloud service happens inside that app, when the user presses send. Admin policy can hide either button, or remove Summarize altogether with `SummarizeEnabled=0` (10.2). Only enterprise-protected services are allowed (Claude under the company's agreement, Microsoft 365 Copilot with work sign-in; never consumer Copilot).

### 9.0 Choosing the app
Summarize looks for installed clients by asking the OS which app handles each link scheme (`claude:`, `ms-officeapp:`, also `ms-copilot:`) and, on Windows, whether the Store package is installed (Store apps register links through the package); it never starts or scans the apps. Exactly one found (and not hidden by policy): use it. Both: the user chooses. None: copy the prompt, reveal the file (the file manager's folder on Linux) and show the toast "No Claude or Copilot app found. Prompt copied and the file is highlighted. Open your assistant, attach the file and paste." Copilot has no Linux client, so on Linux only Claude can be found. An https `CopilotTarget` counts as present.

### 9.1 Claude
- The clipboard holds the prompt followed by the transcript text, then Claude Desktop opens on an empty new chat (`claude://claude.ai/new`). Toast: "Transcript copied. In Claude, click the chat box, press Ctrl+V, then send." The user reviews and sends in Claude.
- The link fills nothing in. Claude warns about any prompt a link fills in ("Use caution before running this prompt"), and a link cannot attach a local file.
- The prompt asks for the summary in the reply, not a file saved to a folder (Claude cannot write to the user's folders).
- If Claude Desktop does not open, `https://claude.ai/new` opens in the browser instead, with the same text on the clipboard.
- The clipboard is opened with the app's window as owner and retried briefly when another app holds it. If it still can't be written, the toast never says "copied": Claude opens, the transcript is highlighted in File Explorer, and the toast says to drag the file into the chat box.

### 9.2 Microsoft 365 Copilot
- No documented link that attaches a local file. Flow: copy the prompt to the clipboard, open the configured Copilot target (default: Microsoft 365 Copilot app or `https://m365.cloud.microsoft/chat`; verify in M8), reveal the transcript in Explorer, toast: "Prompt copied. Attach the highlighted file and paste."
- Copilot cannot save to the folder; the user saves the result. (Revisit if Microsoft ships a file-attach link.)

### 9.3 Prompt template (default, editable)

Stored at `prompts/summary.md` in the app; overridable at `%ProgramData%\SprkNotes\prompts\summary.md` (admin) and `%APPDATA%\SprkNotes\prompts\summary.md` (user). Placeholders: `{basename}`, `{folder}`, `{title}`, `{date}`.

```
The attached file is a meeting transcript from SprkNotes (format sprknotes-transcript/1).
Each statement is one line: - `HH:MM:SS` **Speaker:** text
"Me" is the person who ran SprkNotes. A named speaker (e.g. "Sam Sample") is the only other person on a 1:1 call.
"Others" means one or more remote people when the call had 3+ people or nobody could be identified; do not guess who said an "Others" line.
Lines starting with ">" are events: pauses, people joining or leaving, and audio sources (videos or apps playing sound). Speech during an audio source window may be from a video, not a person in the meeting; treat it that way.
"> `HH:MM:SS` Mark" is a moment the user flagged as important, and "> `HH:MM:SS` Note: text" is a note the user typed at that moment. Give marked moments and notes extra weight, and keep each note's timestamp when you use it.
The front matter and the Meeting context, Participants and Audio sources sections give extra context. Invitees are not proof someone attended. During a group-call period, other participants were not identified.
Speech recognition can mishear words. Fix obvious errors from context, but never invent content.

Create a meeting summary and write it in your reply, headed "{basename} - Summary". Offer a .docx version if you can make one.

Structure:
1. Title, date, time, who actually participated (Participants section; fall back to invitees and say so) and any media played (Audio sources)
2. TL;DR: 3 to 5 bullets
3. Discussion by topic: short bullets
4. Decisions, each with its transcript timestamp
5. Action items table: Owner | Task | Due (only if stated, else "Not stated") | Timestamp
6. Open questions and follow-ups
7. Up to 3 notable quotes with timestamps

Rules: use only the transcript and meeting context. Mark uncertain items "(unclear)". Include personal or health details only when an action item requires them.
```

---

## 10. Configuration

### 10.1 User settings
JSON at `%APPDATA%\SprkNotes\settings.json` (portable mode: next to the exe when `portable.flag` exists). Schema-versioned with migrations.

### 10.2 Admin policy (RMM-friendly)
Admin values win over user settings and lock the matching UI control. Sources, strongest first, decided setting by setting:
- `HKLM\Software\Policies\SprkNotes` (machine registry).
- `%ProgramData%\SprkNotes\policy.json` (machine file): `{"settings": {"Key": {"value": ..., "locked": true}}}`. `locked: false` makes it a starting value instead (10.2b); a bare value counts as locked. Booleans, numbers and arrays are allowed. The file is used only when the folder and the file are owned by SYSTEM, Administrators or TrustedInstaller and no one else may write, delete, re-permission or take ownership of them (inherit-only entries and CREATOR OWNER aside). Otherwise it is ignored and the reason, which names only a SID, is written at startup to `%APPDATA%\SprkNotes\admin.log` (removed again once the file is trusted). This stops a user from creating the folder first and planting a file. The lock script (10.2a) sets exactly these permissions.
- `HKCU\Software\Policies\SprkNotes` (user registry).
- Values may also arrive packed in one string value named `Settings` (`Key=Value;Key=Value`, `|` between the items of a list), which is what the MSI switches `POLICY` and `DEFAULTS` write (10.2a). A separate value of the same name wins over the packed one.
- Path values (`TranscriptsRoot`, `PromptTemplatePath`) are expanded per user at runtime (6.1).
- Keys: `TranscriptsRoot`, `TranscriptRetentionDays` (0 to 3650, 0 keeps forever, 6.6), `CalendarProvider` (`com`/`off`), `ContextPrompt`, `SummarizeEnabled` (0 removes Summarize, 9), `ShowClaudeHandoff`, `ShowCopilotHandoff`, `CopilotTarget`, `PromptTemplatePath`, `FillerRemoval`, `CommitDelaySeconds`, `CustomWords` (multi-string; adds to each person's own list and never locks it, 4.3a).
- Model keys (section 16): `PinnedModel` (`id@version`), `AllowUserModels` (0/1), `AllowedModelHashes` (multi-string, SHA-256 of `model.json`), `RequireSignedModels` (0/1; forced on from 1.0), `ModelPublicKeys` (multi-string, OpenSSH `allowed_signers` lines for Ed25519 keys), `KeepModelVersions` (default 2).
- Context keys (sections 18, 19): `AudioSourceDetection` (0/1), `AudioMergeWindowSeconds`, `CallMergeWindowSeconds`, `AudioSourceExcludePatterns` (multi-string: process names or title regexes), `CallContext` (0/1), `CallPollSeconds`, `NameOneToOneSpeakers` (0/1), `TeamsLocalApi` (0/1, default 1: probed silently at session start).

### 10.2a Deployment scripts (tools/admin-form)
An offline page in the repository (`tools/admin-form/index.html`, no network use) lists every policy key and window preference (a test keeps it equal to `sprk_config::KEYS` plus `UI_KEYS`). The admin marks each setting Not managed, Starting value or Locked and gets:
- **Lock script** (PowerShell, run as SYSTEM). The admin picks where it writes: the registry (`HKLM\Software\Policies\SprkNotes`, typed string, DWORD and multi-string values through the 64-bit view; by default it replaces all SprkNotes registry policy, so it can run again safely), the file (`%ProgramData%\SprkNotes\policy.json`, always written whole, starting values included as unlocked), or both (the registry wins). For the file it first makes Administrators the owner of the folder and sets a protected access list (SYSTEM and Administrators full control, Users read and execute, nothing inherited), then writes the file as UTF-8 and gives it the same access list. Users cannot change either, so this locks even when SprkNotes is installed per user.
- **User install script** (PowerShell, run as the signed-in user, for example a NinjaOne self-service item): finds the newest release on the chosen channel (or a pinned tag) on GitHub, or an MSI in a folder or share, checks the SHA-256 against the release's `SHA256SUMS.txt`, and installs per user with the starting values in `DEFAULTS`. It refuses to run as SYSTEM.
- **Per-machine line** (`msiexec ... ALLUSERS=1 POLICY="..." DEFAULTS="..."`) for Intune, SCCM or GPO.
Starting values are possible for settings with a control in the window: `TranscriptsRoot`, `TranscriptRetentionDays`, the update settings, `AssistantEnabled` and the window preferences (10.2b). Everything else can only be locked. Upgrades keep `POLICY` and `DEFAULTS`. `packaging/admx` has a Group Policy template for the update settings, `TranscriptsRoot`, `TranscriptRetentionDays`, `SummarizeEnabled` and `AssistantEnabled`.

### 10.2b Managed window preferences
`UI_KEYS` are preferences the window keeps (`Theme`, `ThrowbackMode`, `LiveCaptions`, `LiveLine`, `CaptionDelay`, `CaptionSpeakers`, `MicPrompt`, `Hotkey`, `HotkeyKeys`), plus `AssistantEnabled`. The app hands the window their raw locked and starting values from every source above; the window drops values that don't fit (an unknown theme, a shortcut without Ctrl, Alt or Win).
- **Locked:** the control stays visible but disabled, with a small lock. Hovering it shows "This option is managed by your administrator." The same text is used for the save folder, the assistant switch and the update channel. A locked value is never stored as the person's own choice, so lifting the lock brings their choice back.
- **Starting value:** used until the person changes that preference. The window keeps a list of preferences the person chose; for stores from before 0.2.0-alpha.10 a value counts as chosen only when it differs from the built-in default.
- Not managed yet: which sources are on (Me, Others) and the device picks.

### 10.3 Models
See section 16.

---

## 11. Packaging and deployment

One release = one version = all artifacts, built by `scripts/release.ps1` from the root `Cargo.toml` version.

| Artifact | Use | Notes |
|---|---|---|
| `SprkNotes_<ver>.msixbundle` | Intune (LOB app), manual install | One file containing x64 + arm64. Per-user, no admin. Requires a trusted code-signing cert. MSIX version is `<ver>.0`. |
| `SprkNotes_<ver>_arm64.msi` + `SprkNotes_<ver>_x64.msi` | NinjaOne, GPO | Built with WiX v5+ (MSI is single-arch by design). Per-user default; per-machine via `ALLUSERS=1`. |
| `Install-SprkNotes.ps1` | NinjaOne | Detects OS architecture, installs the matching MSI silently, logs to `%ProgramData%\SprkNotes\install.log`. Includes `-Uninstall`. One script for the whole fleet. |
| `SprkNotes_<ver>.intunewin` | Intune (Win32 app) | Optional alternative: MSIs + script wrapped with IntuneWinAppUtil, with detection rule docs. |
| `SprkNotes_<ver>_portable.zip` | No-install use | Contains `arm64\` and `x64\` builds plus a tiny `SprkNotes.exe` launcher that starts the native build. Settings stored beside the exe. Delete the folder to remove. |
| `sprkctl.exe` (arm64 + x64) | All | Admin CLI shipped inside every artifact (section 16.6). |
| `<model-id>@<model-ver>.sprkmodel` | All | Model packs ship **separately from the app** with their own version. One default pack is also bundled read-only in the app so it works out of the box. |
| `Install-SprkModel.ps1` | NinjaOne / Intune | Wraps `sprkctl model install --scope machine`. Runs as SYSTEM. One script for the whole fleet. |
| `SHA256SUMS.txt`, `release-manifest.json` | All | Hashes and the version of every artifact. |

**Alignment checks in `release.ps1`:** every artifact reports the same version (`SprkNotes.exe --version` per arch, MSI ProductVersion, MSIX manifest); fail the release otherwise.

**Uninstall** never deletes transcripts. Cache and settings removal is opt-in.

**Signing:** all executables, MSIs and MSIX are signed (company cert or Azure Trusted Signing). Unsigned builds are dev-only.

**CI:** Forgejo Actions on a Linux runner for lint, portable tests and cross-compiles. Windows tests and release packaging run in the Windows 11 VM on the dev host (13.4), driven by `scripts/winvm.sh`; a Forgejo runner can be installed in that VM later. WiX and MSIX tooling need Windows.

---

## 12. Security and privacy checklist

- [ ] No audio written to disk anywhere (code search + runtime file-activity test).
- [ ] No outbound network connections from SprkNotes except the model index and pack downloads (firewall log shows only `localhost` Teams API traffic, plus the model host when downloads are on; nothing at all with `ModelDownload=0`). sprkctl's only network use is the admin-run `model sync` from an internal UNC share.
- [ ] Logs redacted: no transcript text, subjects, names, bodies.
- [ ] WER heap dumps disabled for the app.
- [ ] Tauri CSP strict, no remote content, capabilities minimal per window.
- [ ] File access scoped to transcripts root, settings and models.
- [ ] Retention (6.6): with `TranscriptRetentionDays` set, transcripts past it leave the folder within a day; the running and the open transcript never do.
- [ ] Third-party licenses collected into `THIRD_PARTY_NOTICES.md`.
- [ ] Repo scan for secrets, IDs and real names before each push.
- [ ] Model packs: hashes verified on every load; signature required from 1.0 (pilot: hash allow-list); packs never execute code; zip extraction blocks path traversal and size bombs.
- [ ] Model signing private key never in the repo or on endpoints; signing done only through the 1Password SSH agent (16.10).
- [ ] Audio source titles and participant names never appear in logs; excluded apps/patterns honored before anything is stored.
- [ ] UI Automation reads are read-only and limited to browser tab strips (18.3). No UI Automation of Teams.

---

## 13. Testing and acceptance

### 13.1 Automated
- Unit: format writer, front matter finalize, naming/sanitizing, dedupe, filler filter, statement splitting, meeting selection, policy overrides, recovery.
- Integration: feed fixture audio (both streams) through the pipeline, compare to expected transcript (WER threshold).
- Models: manifest parsing, hash allow-list and Ed25519 SSHSIG signature checks, resolver precedence (16.4), truncated/corrupt pack rejected, path-traversal zip rejected, rollback, pruning, no swap during an active session.
- `check-terms.sh` (runs on the Linux host and in CI): fails on "record", "recording", "recorded" (whole words) in UI strings, installer text, README and the admin guide. Developer docs (CLAUDE.md, SPEC.md, ADRs) are excluded so they can state the rule.

### 13.2 Manual / device
- **Bleed test:** laptop speakers on, play a fixture through system audio while silent user, then while user talks. Target: ≤ 2% duplicate lines.
- **Crash test:** kill the process mid-session. File holds all committed lines; recovery prompt works.
- **Scroll test:** scroll up during a busy session for 60 s; view must not move; "Return to live" works.
- **Device change test:** plug/unplug headset and Bluetooth mid-session; session continues.
- **Audio source test:** play a video in Firefox and Edge; pause 20 s and resume (one activity, gap counted); stop at 1:30 and wait 2:00 (duration 1:30); switch to a different video (new activity); excluded app never appears.
- **Call context test:** 1:1 Teams call (remote speaker named); add a third person (switch to Others within one poll + confirm cycle, event line written); drop back to 2 (name restored); unscheduled call works; Teams closed, Teams API disabled, or pairing declined: no prompt, no error, labels fall back to Others, Settings shows the provider as unavailable.
- **Offline test:** with networking disabled, every feature except the AI handoff works identically.
- **Model update test:** while transcribing, install a new pack as SYSTEM. Current session is untouched; next session uses the new model; `rollback` restores the old one; a deliberately broken pack is rejected and the app keeps working.

### 13.2a Per-milestone ARM64 check (manual, Snapdragon laptop)
For any milestone touching audio, ASR, UI or packaging: copy the ARM64 portable build to the Snapdragon laptop, run a 5-minute synthetic session (fixture played through speakers + talking), confirm transcript, labels, scrolling and mini controller, and record the result in the milestone report.

### 13.3 Performance gates
| Metric | Snapdragon X 16 GB | Intel 16 GB |
|---|---|---|
| Real-time factor (both streams) | ≤ 0.3 | ≤ 0.5 |
| Line visible after utterance ends | ≤ 2 s | ≤ 3 s |
| RAM while transcribing | ≤ 1.5 GB | ≤ 1.5 GB |
| CPU when idle (not transcribing) | ~0% | ~0% |

Intel devices that miss the gates are documented as unsupported. Gates are measured **only on the real laptops**; numbers from the dev host or VM are informational.

### 13.4 Test environments
| Environment | Hardware | Runs | Does not run |
|---|---|---|---|
| Dev host | CachyOS, x86_64 desktop | Portable crate tests with fakes, engine accuracy on fixtures, clippy/fmt, cross-compile x64 + ARM64 Windows | Anything needing Windows APIs; ARM64 execution; performance gates |
| Windows VM `sprk-winvm` | Windows 11 x64 guest on KVM, virtio drivers, PipeWire/SPICE audio, OpenSSH server | Full workspace tests, WASAPI capture/loopback and AEC behavior, Tauri UI, classic Outlook COM (test mailbox, no PHI), Teams local API, packaging and installer tests | ARM64 execution; performance gates |
| Snapdragon laptop | Dell Snapdragon X, 16 GB | ARM64 portable build, 13.2a check, ARM performance gates | Development tools |
| Intel laptop | Intel x64, 16 GB | x64 performance gates | Development tools |

- **ARM64 emulation is not used**: a Windows ARM64 guest on an x64 host would run under full CPU emulation, too slow for meaningful audio or latency testing.
- **Wine is not used** for app testing (WebView2, WASAPI and COM behavior differ from real Windows).
- The VM gets a dedicated test identity with a synthetic mailbox/calendar if Outlook and Teams integration tests are needed.

---

## 14. Milestones

| # | Milestone | Acceptance |
|---|---|---|
| M0 | Scaffold + dev environment | Workspace with platform seam (3.4); portable crates test on the Linux host; both Windows targets cross-compile with cargo-xwin; `scripts/winvm.sh` syncs and runs tests in the Windows VM; Tauri app opens in the VM; version script; ADR-001 and ADR-002-dev-environment |
| M1 | Engine spike + model format | Engine trait with one sherpa-onnx adapter; `model.json` v1 schema; CLI transcribes a WAV and live mic from a model folder (no hard-coded paths); benchmark candidates on ARM and Intel; ADR-003 picks the default model |
| M2 | Capture | Mic + loopback captured together, device changes handled, Me/Others labels in CLI output |
| M3 | Writer | Format 5.1 exactly, append + flush, commit buffer, finalize, recovery; crash test passes |
| M4 | Bleed | Windows AEC control, APM fallback, transcript dedupe; bleed test passes |
| M5 | Main UI | Start/Pause/End, rename, live pane scroll behavior (8.2), status pill |
| M6 | Mini controller + tray | Floating pill with waveform and controls, tray, optional hotkeys |
| M7 | Library + exports | List, search, folders, View in folder, md/txt/docx/json export |
| M8 | Outlook | Classic Outlook COM provider, platform detection, naming, context prompt; silent 'unavailable' on new Outlook |
| M9 | AI handoff | Claude link with file + folder, Copilot clipboard flow, editable template, policy toggles |
| M10 | Model management | `.sprkmodel` packs, `sprkctl`, machine/user/portable stores, incoming import, `active.json`, smoke test, rollback, pruning, **hash allow-list** (16.10 pilot tier), Settings > Models, `Install-SprkModel.ps1`; model update test passes |
| M11 | Audio sources | Session enumeration, metering, title resolution, merge window, exclusions, events + finalize section, naming fallback; audio source test passes |
| M12 | Call context | Provider chain (19.2), participant tracking, labeling modes with hysteresis, events, naming; call context test passes |
| M13 | Packaging | MSIX bundle, MSIs + install script, .intunewin, portable zip, code signing, aligned release (sprkctl included) |
| M14 | Hardening | Checklist 12 complete, accessibility pass (keyboard, screen reader labels), README + admin guide (incl. model and context runbooks) |
| M15 | Model signing (1.0 gate) | Ed25519 SSHSIG signing via the 1Password SSH agent, `sprkctl model sign/verify`, key rotation with two keys, `RequireSignedModels` enforced; 1.0 cannot ship without it |

---

## 15. Open items

- Code-signing source (internal certificate deployed by NinjaOne for the pilot).
- Windows 11 VM licensing (evaluation edition vs. licensed copy) and whether a test Outlook/Teams identity with a synthetic calendar is available for the VM.
- Policy approval for building with a personal Claude account on personal hardware.
- Confirm Claude and Microsoft 365 Copilot are approved for PHI under company agreements before enabling handoff buttons broadly.
- Confirm Documents is OneDrive-redirected (Known Folder Move) on target devices.
- NPU (QNN) acceleration for v1.1.
- Bundled default model: which pack ships inside the app (decide after M1 benchmarks, weigh installer size).
- Model signing (required for 1.0, not for pilot): named key owner and backup holder, dedicated 1Password vault, one-page key SOP (16.10).
- Teams local API: availability unknown; the app probes it silently at each session start (19.2). Confirm in the M12 spike.
- Optional internal model share for `sprkctl model sync` (UNC path and who maintains it).

---

## 16. Transcription models and updates

### 16.1 Goals
- Swap, update or roll back the transcription model **without reinstalling the app**.
- Same mechanism for managed fleets (RMM/Intune), single users, and the portable zip.
- A broken, partial or tampered model must never break transcription; the app falls back to the last good model.
- Never change models in the middle of a session.

### 16.2 Why not prefix renaming (`new.` / `update.` -> `current.`)
The drop-in idea is kept; the rename mechanics are replaced because:

| Problem with prefix renaming | Fix in this design |
|---|---|
| A model is a folder of several files (encoder, decoder, joiner, tokens), not one file | Ship one `.sprkmodel` pack file |
| App may start while RMM is still copying, and load a half-written model | Packs are zips with SHA-256 hashes in a manifest; a partial file fails verification and is skipped until complete |
| Windows locks files in use, so renaming the current model can fail | Never rename in place. Each version gets its own folder; a small `active.json` pointer is switched atomically |
| No rollback once `current.` is overwritten | Previous version kept; `active.json` records it; one-step rollback |
| Users cannot write to `%ProgramData%`, so a user-level app cannot promote machine models | Machine models are imported by `sprkctl` running as SYSTEM (RMM). The app only reads machine scope |
| Nothing says which engine, language or app version a model needs | `model.json` manifest declares engine, features and `min_app_version` |
| No protection against a swapped or tampered model | Pilot: admin-set hash allow-list. 1.0: mandatory Ed25519 signature (16.10) |
| Per-user AppData copies (hundreds of MB per user) | Machine store in `%ProgramData%` shared by all users |

### 16.3 Stores and layout
Three stores share one layout:

| Store | Path | Written by |
|---|---|---|
| Bundled (read-only) | `<app>\models\` | Installer. Holds the default pack so the app works out of the box |
| Machine (managed) | `%ProgramData%\SprkNotes\models\` | `sprkctl` as SYSTEM / admin (RMM, Intune) |
| User | `%LOCALAPPDATA%\SprkNotes\models\` (MSIX: package-virtualized, removed on uninstall) | The app itself (Import, incoming folder), only if `AllowUserModels=1` |
| Portable | `<zip root>\models\` | The app itself |

```
models\
  incoming\                                   # drop .sprkmodel files here
  parakeet-tdt-0.6b-int8@2026.11.0\
    model.json
    model.sig                                 # Ed25519 OpenSSH signature (SSHSIG) of model.json (required from 1.0)
    encoder.int8.onnx  decoder.int8.onnx  joiner.int8.onnx  tokens.txt
  parakeet-tdt-0.6b-int8@2027.01.0\
  active.json                                 # {"active":"parakeet-tdt-0.6b-int8@2027.01.0","previous":"...@2026.11.0","updated":"<iso8601>"}
  import-log.jsonl                            # one line per import attempt: pack, result, reason
```

### 16.4 Which model loads (resolver)
Evaluated at app launch and again at each session start:
1. Policy `PinnedModel` if set and valid (in any store).
2. Machine store `active.json`.
3. User/portable store `active.json` (only if `AllowUserModels=1` or no policy exists).
4. Bundled default.

If the chosen model fails verification or loading, fall back to the next valid candidate (previous version first), log it, and show a quiet notice in Settings. Transcription keeps working.

### 16.5 Manifest (`model.json`, schema 1)
```json
{
  "schema": 1,
  "id": "parakeet-tdt-0.6b-int8",
  "version": "2027.01.0",
  "display_name": "Parakeet TDT 0.6B (int8)",
  "engine": "sherpa-onnx/offline-transducer",
  "languages": ["en"],
  "sample_rate": 16000,
  "features": { "punctuation": true, "casing": true, "streaming": false },
  "accelerators": ["cpu"],
  "min_app_version": "0.4.0",
  "files": {
    "encoder": "encoder.int8.onnx",
    "decoder": "decoder.int8.onnx",
    "joiner": "joiner.int8.onnx",
    "tokens": "tokens.txt"
  },
  "sha256": { "encoder.int8.onnx": "<hex>", "decoder.int8.onnx": "<hex>", "joiner.int8.onnx": "<hex>", "tokens.txt": "<hex>" },
  "smoke_test": { "fixture": "builtin:pangram-en", "expect_contains": ["quick", "fox"] },
  "license": "<SPDX id>",
  "source": "<upstream URL>",
  "notes": "Changelog for this model version"
}
```
- `files` keys are roles the adapter looks up (`sherpa-onnx/offline-transducer`: encoder, decoder, joiner, tokens, and optionally `bpe_vocab`, the tokenizer vocabulary that lets the model take custom-word hints, 4.3a; `sherpa-onnx/whisper`: encoder, decoder, tokens; `sherpa-onnx/vad-silero`: vad). A voice activity model is a pack of its own with `features` all false.
- `engine` must match an adapter compiled into the app (17.2). New weights for a supported engine family need **no app update**. A new engine family needs an app release with a new adapter.
- Versions use `YYYY.MM.patch` so they sort correctly.

### 16.6 Import and promotion flow
Same steps for every store; only the actor differs.

1. **Detect:** at launch, at session start, and on a folder watch of `incoming\`, look for `*.sprkmodel`. Ignore `*.partial` and files modified in the last 10 s (copy still in progress).
2. **Verify:** open zip (a partial file fails here), block path traversal and oversized entries, parse `model.json`, check schema, engine adapter exists, `min_app_version`, every SHA-256, and signature if required.
3. **Extract** to `models\.staging\<id>@<version>\`, then rename the folder to `models\<id>@<version>\` (atomic, same volume).
4. **Smoke test:** load the model in a separate worker and decode the built-in fixture; check `expect_contains`. Optional benchmark records real-time factor in the import log.
5. **Activate:** write `active.json` via temp file + atomic replace, recording `previous`. Skipped if the pack was imported with `--no-activate` or policy pins another model.
6. **Apply:** the app loads the new model at the **next session start**. A running session keeps its model until it ends.
7. **Clean up:** move the pack to `incoming\processed\` (or delete), prune old versions beyond `KeepModelVersions` (never the active or previous).
8. **Reject:** on any failure, move the pack to `incoming\rejected\` with `<pack>.reason.txt`, log to `import-log.jsonl`, keep the current model.

**Who runs it:**
- **Machine store:** `sprkctl model install --scope machine <pack>` as SYSTEM (wrapped by `Install-SprkModel.ps1` for NinjaOne/Intune). RMM can also just copy into `%ProgramData%\SprkNotes\models\incoming\` and run `sprkctl model import --scope machine`.
- **User and portable stores:** the app does steps 1 to 8 itself, or the user uses Settings > Models > Import.

### 16.7 Admin CLI: `sprkctl`
Shipped with every artifact (arm64 + x64). Exit codes are RMM-friendly (0 ok, 10 verify failed, 11 smoke test failed, 12 incompatible, 20 not elevated for machine scope).

```
sprkctl model pack <folder> -o <file.sprkmodel>
sprkctl model sign <file.sprkmodel> --pubkey <key.pub>   # 1.0: signs model.json via ssh-keygen -Y sign + the 1Password SSH agent
sprkctl model verify <file.sprkmodel> [--require-signature]
sprkctl model hash <file.sprkmodel>               # prints the SHA-256 of model.json for AllowedModelHashes
sprkctl model allow <file.sprkmodel> --scope machine   # pilot tier: adds that hash to HKLM AllowedModelHashes (elevated)
sprkctl model install <file.sprkmodel> --scope machine|user [--no-activate] [--pin]
sprkctl model import --scope machine|user        # process incoming\
sprkctl model list [--scope ...] [--json]
sprkctl model activate <id@version> --scope ...
sprkctl model rollback --scope ...
sprkctl model remove <id@version> --scope ...
sprkctl model bench [<id@version>]               # real-time factor on this device
sprkctl model sync --from <\\server\share\models> --scope machine   # optional: pull newest packs from an internal share
```
`sync` reads only from an internal file share configured by the admin; the app itself never downloads models.

### 16.8 Settings > Models (UI)
- Shows active model, version, engine, source store, last benchmark.
- Installed list with **Switch** and **Roll back**; **Import model pack** button (user/portable scope only).
- When policy pins or manages the model, controls are read-only with "Managed by your organization".

### 16.8a Speed check (decode threads)
- Desktop decode threads used to be fixed at `min(4, logical cores)`. Now, once per model and machine, the app loads the active model at a couple of thread counts (half the default, the default and twice it, within the cores and at most 8) and times a decode of a 3 s built-in clip (made in code: voiced tones at syllable rate, no voice, nothing read from or written to disk) after one warm-up decode. It keeps the fewest threads within 10% of the fastest (more threads add heat for little speed). The same self-check idea as the phone tuning (ADR-015 Decision 2), in `sprk_asr::tune`.
- Runs in the background at launch when the active model was never checked on this PC, after a model download, and on **Check again** in Settings. Never during a session; a Start while it runs calls it off (its result is dropped and it runs again later). Refused during a session from Settings.
- Kept in `%APPDATA%\SprkNotes\speed.json`, keyed by `id@version` and machine (processor type, logical cores, computer name), so a roaming profile does not carry one PC's choice to another.
- Any error (no model, a load or decode failure, a fallback model loaded instead) keeps the default. `SPRK_ASR_THREADS` still wins over everything, and then no check runs; Settings says the threads are set on this PC.
- Settings shows "Speed: 3.2x real time on 4 threads" (times faster than real time, 1 / real-time factor) under the transcription model, with **Check again**. A new choice takes effect when the warm model reloads (4.6), at the latest the next Start.

### 16.9 Release process for a new model (runbook outline)
1. Convert/obtain the model, place files in a folder with `model.json`.
2. `sprkctl model pack`, then `sprkctl model sign` (1.0) or record the hash with `sprkctl model hash` (pilot).
3. Test on one Snapdragon and one Intel device: `install --scope machine --no-activate`, `bench`, `activate`, run a test session, `rollback` check.
4. Publish the pack to the internal share / RMM library; deploy `Install-SprkModel.ps1` to a pilot group, then everyone.

### 16.10 Model trust tiers (pilot vs. 1.0)
Signing is **mandatory for the 1.0 release**. Pilot builds (0.x) may run without keys using the hash allow-list.

| Tier | Applies to | Control | Behavior |
|---|---|---|---|
| **Pilot (0.x)** | Managed pilot devices | `AllowUserModels=0` + `AllowedModelHashes` in HKLM, written by `Install-SprkModel.ps1` | Only admin-approved packs load. Bundled default is always trusted. Unknown models show "Unverified" and are refused when any allow-list exists |
| **1.0 and later** | All installs | `RequireSignedModels=1` (default and enforced; policy cannot turn it off) + `ModelPublicKeys` | Every pack must carry a valid Ed25519 signature from a trusted key. Hash allow-list still works as an extra restriction |

**Signing practice (1.0), using 1Password:**
- **Format:** Ed25519 key, OpenSSH signature format (SSHSIG) with namespace `sprknotes-model`, over canonical `model.json` (which already holds every file hash). Admins can also check a pack by hand with `ssh-keygen -Y verify`.
- **Where the key lives:** generated inside 1Password as an SSH key item in a dedicated vault (`SprkNotes Signing`). The 1Password SSH agent signs on request after a Windows Hello / 1Password approval; **the private key never leaves 1Password**. `sprkctl model sign` calls `ssh-keygen -Y sign -n sprknotes-model -f <public key>` against the agent.
- **People:** a named **key owner** (signs releases) and a **backup holder** with their own separate key in a separate vault. Vault access limited to those two plus 1Password account recovery admins. Ownership is assigned to roles (for example "SprkNotes release owner"), recorded in the SOP and the risk register.
- **Two-person check:** the person who builds and tests a pack records its `model.json` hash; the signer confirms the hash matches before approving the signature.
- **Keys in the app:** both public keys are listed in `ModelPublicKeys` (HKLM policy, `allowed_signers` format) and compiled into the app as a fallback trust root.
- **Rotation / revocation:** rotate yearly or when a holder leaves: add the new key by policy, re-sign current packs, remove the old key by policy. No app update needed. If both keys are lost or compromised, ship an app release with new embedded keys.
- **Records:** a signing log (date, pack, hash, signer, approver) kept with the SOP; `import-log.jsonl` on devices records which key verified each pack.
- **Never:** private keys exported, in the repo, in CI variables, or in plain files.
- **Upgrade path:** if the org later adopts an HSM or cloud key service, the signature verifier is behind a trait; add a verifier, re-sign, rotate keys by policy.

---

## 17. Extensibility

### 17.1 Principles
- Every replaceable part sits behind a Rust trait with a small registry. Adding a part means adding an adapter and an ADR, not editing the pipeline.
- Data formats are versioned (`sprknotes-transcript/N`, `model.json` schema N, settings schema N) with forward migrations and tests.
- Config-driven where possible so admins can extend without code.

### 17.2 Extension points
| Extension point | Trait / mechanism | Examples |
|---|---|---|
| Speech engine adapter | `AsrEngine` keyed by `model.json` `engine` | `sherpa-onnx/offline-transducer`, `sherpa-onnx/whisper`, `sherpa-onnx/offline-ctc`, future `qnn` variants, `whisper.cpp` |
| Voice activity detection | `Vad` | Silero, TEN-VAD |
| Echo cancellation | `EchoCanceller` | Windows AEC, WebRTC APM |
| Exporters | `Exporter` (input: parsed transcript) | md, txt, json, docx; later srt/vtt, pdf |
| Calendar providers | `CalendarProvider` | Outlook COM (classic); later other local sources |
| AI handoff targets | Config entries: name, launch template, prompt template, policy key | Claude, M365 Copilot; new targets added by config |
| Post-processing | `SegmentFilter` chain in the commit buffer; engine wrappers for fixes that should reach live text too | dedupe, filler removal; custom words (`custom_words::Corrected`, 4.3a) |
| Audio source resolvers | `AudioSourceResolver` chain (18.3) | media session, browser tab UIA, window title, process name |
| Call context providers | `CallContextProvider` chain (19.2) | calendar (COM), Teams local API, Teams call window title; later Zoom |

### 17.3 Compatibility rules
- Readers accept the current and previous transcript format versions.
- A model pack declaring an unknown `engine` or a higher `min_app_version` is rejected with a clear reason, never half-loaded.
- Removing an extension point or changing a trait needs an ADR and a migration note in CHANGELOG.md.

---

## 18. Audio source detection (context)

### 18.1 Purpose
Record which apps were heard through system audio (a Teams call, a YouTube video in Firefox, a training module), with titles and accurate durations. Used for transcript context, naming fallback (6.2) and the AI summary. On by default; per-user toggle; admin policy can force off.

### 18.2 Detecting sound per app
- Enumerate audio sessions on every active render endpoint (`IAudioSessionManager2`), with session-created notifications so new apps are picked up immediately.
- Poll each session's peak meter (`IAudioMeterInformation`) every 250 ms. **Audible** = peak above about -50 dBFS for at least 300 ms. Muted sessions count as silent.
- Ignore SprkNotes itself and the Windows system-sounds session.
- Map the session's process to the owning app: browsers play audio from helper/content processes, so walk the parent-process chain to the main browser process and its windows.
- Only runs while transcribing. Pause closes open activities at the pause moment; resume re-detects.

### 18.3 Finding the title (resolver chain, first hit wins)
1. **Media session** (Windows Global System Media Transport Controls): title and artist the app publishes (browsers publish the video/page media title; Spotify and others publish track info).
2. **Browser tab with the audio indicator** via UI Automation on the tab strip (Chrome, Edge, Firefox). Confirm each browser's accessible tab names in the M11 spike.
3. **Top-level window title** of the owning app, only when the app has exactly one titled window. Never for browsers (their window title is the focused tab, not the tab making sound) and never when several windows could be the source; the title is then left out.
4. **App name** from the executable's file description.
- Strip browser suffixes (" - Mozilla Firefox", " - Google Chrome", " - Microsoft Edge"). Matching rules live in a config file so they can be tuned without a release.

### 18.4 Timing rules
An **activity** = one app + one title, from first audible moment to last audible moment.

| Setting | Default | Range | Why |
|---|---|---|---|
| Merge window (media and general apps) | **30 s** | 10 to 300 s | Covers buffering, short pauses, ad breaks |
| Merge window (call apps: Teams, Zoom, Webex, Phone Link) | **120 s** | 30 to 600 s | Calls have natural silences; avoids splitting one call into many |
| Minimum activity length | 3 s | 1 to 30 s | Ignores notification chimes |

Rules:
- Silence shorter than the merge window followed by sound again = **same activity; the silent gap counts toward duration** (plays to 1:30, silent 20 s, resumes -> continuous, gap included).
- Silence that reaches the merge window = **activity ends at the last audible moment**, not when the window expired (stops at 1:30, nothing by 2:00 -> duration 1:30).
- A **title change** (new video, new track) ends the current activity at the last audible moment and starts a new one.
- Several apps can be active at once; each is tracked separately.
- Durations are measured on the session clock, so they line up with transcript timestamps.

### 18.5 Output
- **Live:** activity is tracked in memory only. No start or end event lines are written to the transcript (changed after pilot feedback: they were noise, and a wrong title was worse than none). Parsers still read the `Audio source started/ended` lines of older transcripts.
- **Finalize:** `audio_sources` in front matter and the **Audio sources** table (5.1). JSON export includes `audio_sources[]`.
- **Crash:** everything needed is already in the event lines; recovery rebuilds the table from them.

### 18.6 Privacy
- Window and tab titles can contain PHI (for example a patient record tab). They are written only into the transcript, never to logs.
- `AudioSourceExcludePatterns` (policy + user setting): process names or title patterns that are never captured. Excluded activities are omitted entirely, not masked.
- Detection reads metadata only; it never captures or stores another app's audio separately.

---

## 19. Call context and speaker naming

### 19.1 Purpose
Know who the user is actually in a call with (scheduled or not), keep that list current during the call, and label remote speech with the other person's name on 1:1 calls.

### 19.2 What is possible on-device, and the provider chain
Everything here is local: no Graph, no Entra, no cloud. No supported local interface exposes a Teams call's full participant list, and the participants-pane reader is out of scope, so SprkNotes reliably knows **whether** the user is in a call, **whether it is 1:1 or a group**, and **the other person's name on 1:1 calls**. Group-call participants are not individually identified.

| # | Provider | Gives | Confidence | Notes |
|---|---|---|---|---|
| 1 | Calendar (section 7, classic Outlook only) | Invitees, platform, subject | Low for attendance | Invitees are not proof of who joined |
| 2 | Teams local API (optional, on by default) | In a call/meeting: yes/no, start/end | High for state, no names | Local WebSocket on `localhost`. **Probed silently at each session start**: if Teams is not running, the API is disabled in Teams privacy settings, or pairing is not approved, the provider is marked unavailable for that session with no prompt or error. Status shown only in Settings. |
| 3 | Teams call window title | 1:1: the other person's display name. Group: meeting/chat title | Medium | Read with standard window enumeration (no UI Automation). Parsing rules in a config file so Teams UI changes can be patched without a release |

**Combining signals:**
- **In a call:** provider 2, or a Teams call window exists (provider 3).
- **1:1 vs group:** a call window title that parses as a single person's name -> 1:1. Teams turns a 1:1 call into a new group call when a third person is added, which replaces the call window/title; that change is the group signal. Anything that does not parse cleanly -> `unknown`.
- **Name on 1:1:** the parsed window title. If unavailable, the calendar invitee only when the matched meeting has exactly one other invitee **and** the call parses as 1:1.
- If every provider is unavailable, labeling stays `unknown` (Others) and nothing is shown to the user during the session.

### 19.3 Polling
- While transcribing: window title check every **15 s** (5 to 60 s, `CallPollSeconds`); cheap and local. Teams local API events are used when available.
- Nothing runs when not transcribing.
- The 1:1 participant and group periods are tracked with session-clock times.

### 19.4 Labeling modes (speaker attribution)
| Mode | When | Remote (system audio) speech labeled as |
|---|---|---|
| `named` | Confirmed 1:1 call with a known name | That person's display name |
| `group` | Call became a group call | `Others` |
| `unknown` | No reliable signal, Teams closed, or providers unavailable | `Others` |

- Mic speech is always **Me**.
- **Switching needs 2 consecutive polls that agree** (about 30 s at default) to avoid flapping. Between first sign of change and confirmation, remote lines are labeled `Others` (when unsure, never guess a name). The commit delay (4.4) lets most lines get the right label before they are written.
- Every mode change writes an event line, e.g. `> \`00:20:05\` Call became a group call: remote speakers labeled Others` and `> \`00:31:40\` Back to 1:1 with Sam Sample: remote speaker labeled Sam Sample`.
- Labels only apply to lines committed after the change; existing lines are never rewritten.
- **Limitations:** group-call participants are not named; someone in the same room as the user is labeled Me; dial-in and room-device participants show the name Teams displays; non-Teams calls (Zoom, phone) stay `unknown`.

### 19.5 Naming
- 1:1 call: `Meeting with <Name>`. Unscheduled group call: the Teams call window title. (Position 2 in the 6.2 chain.)

### 19.6 Zoom and others
- v1: Zoom meetings come from the calendar (classic Outlook), and Zoom audio is detected as an audio source (18). No Zoom call context.
- Later: a `CallContextProvider` for Zoom window titles if needed.

### 19.7 Privacy and security
- Participant names go only into the transcript; never into logs.
- The Teams local API pairing token is stored in Windows Credential Manager (DPAPI), never in settings files.
- No UI Automation of Teams. Window titles are read with standard Windows calls only.

### 19.8 Out of scope
- Reading the Teams participants pane (UI Automation): removed; unsupported and brittle.
- Cloud roster data (Graph meeting events, webhooks): conflicts with the on-device rule.
