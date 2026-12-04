#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assistant;
mod custom_words;
mod hotkey;
mod library;
mod mic_watch;
mod model_download;
mod models;
#[cfg(windows)]
mod net;
mod net_unix;
mod retention;
mod save_location;
mod shell;
mod speed;
mod updater;
mod warm;

use sprk_audio::cpal_backend::CpalBackend;
use sprk_audio::live::Backend;
use sprk_audio::live::Preferred;
use sprk_core::payload::{event, status_name, CaptionPayload, DroppedPayload, LinePayload, Phase};
use sprk_core::session::Launch;
use sprk_core::settings::{commit_config, source_of};
use sprk_pipeline::host::{Events, StartParams, UiLine, UiStatus};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

/// Session state shared with the phone app (ADR-015).
pub(crate) type AppState = sprk_core::session::Sessions;

struct TauriEvents(AppHandle);

impl Events for TauriEvents {
    fn line(&self, l: UiLine) {
        self.0.state::<assistant::Assistant>().feed(&l);
        let _ = self.0.emit(event::LINE, LinePayload::from(l));
    }
    fn status(&self, s: UiStatus) {
        let v = status_name(s);
        let _ = self.0.emit(event::STATUS, v);
        shell::on_status(&self.0, v);
    }
    fn problem(&self, kind: &str) {
        let _ = self.0.emit(event::PROBLEM, kind);
    }
    fn captions_wanted(&self) -> (bool, bool) {
        shell::captions_wanted(&self.0)
    }
    fn named(&self, title: &str) {
        let _ = self.0.emit(event::NAMED, title);
    }
    fn dropped(&self, speaker: &'static str, text: &str) {
        let _ = self.0.emit(
            event::DROPPED,
            DroppedPayload {
                speaker: speaker.to_string(),
                text: text.to_string(),
            },
        );
    }
    fn levels(&self, me: f32, others: f32) {
        // Only the main window has the source buttons.
        let _ = self.0.emit_to("main", event::LEVELS, [me, others]);
    }
    fn caption(&self, c: &sprk_pipeline::host::UiCaption) {
        let _ = self.0.emit(event::CAPTION, CaptionPayload::from(c));
    }
}

/// Typed command: the UI shows the version it is running.
#[tauri::command]
fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Admin policy (SPEC 10.2): machine registry, then a trusted `policy.json`, then user registry.
fn policy() -> sprk_config::AppPolicy {
    sprk_config::admin_policy()
}

/// Say once per start why `%ProgramData%\SprkNotes\policy.json` was ignored, in
/// `%APPDATA%\SprkNotes\admin.log` (SPEC 10.2a). Only file permissions are named, never content.
fn note_policy_file() {
    let Some(log) = models::user_data_dir().map(|d| d.join("SprkNotes").join("admin.log")) else {
        return;
    };
    match sprk_config::machine_policy_file() {
        Err(why) => {
            if let Some(d) = log.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(
                &log,
                format!("policy.json was ignored because {why}. Run the SprkNotes lock script again as SYSTEM to fix its permissions.\r\n"),
            );
        }
        Ok(_) => {
            let _ = std::fs::remove_file(&log);
        }
    }
}

/// Window preferences an admin set (SPEC 10.2b): `locked` values make the control read-only,
/// `defaults` apply until the person changes that preference. Raw text; the window checks it.
#[derive(serde::Serialize)]
struct ManagedPrefs {
    locked: std::collections::BTreeMap<String, String>,
    defaults: std::collections::BTreeMap<String, String>,
}

#[tauri::command]
fn managed_prefs() -> ManagedPrefs {
    let m = sprk_config::admin_ui();
    ManagedPrefs {
        locked: m.locked,
        defaults: m.defaults,
    }
}

fn transcripts_root(app: &AppHandle, policy: &sprk_config::AppPolicy) -> Result<PathBuf, String> {
    save_location::current(app, policy)
        .map(|(p, _)| p)
        .ok_or_else(|| "no Documents folder".to_string())
}

/// Audio source and call context detection (SPEC 18, 19). Windows only; the inputs are built on
/// the session thread. Defaults until the policy settings are wired in (M14).
#[cfg(windows)]
fn context_config(p: &sprk_config::AppPolicy) -> Option<sprk_pipeline::host::ContextConfig> {
    use sprk_context::sources::AudioSessionSource;
    use sprk_context::win::{WasapiSessions, Windows};
    use sprk_context::WindowEnumerator;
    use sprk_pipeline::host::{ContextConfig, ContextInputs};
    Some(ContextConfig {
        make_inputs: Box::new(|| {
            let (w, s) = (Windows, WasapiSessions::default());
            ContextInputs {
                windows: Box::new(move || w.windows()),
                sessions: Box::new(move || s.sessions()),
                calendar: Box::new(current_meeting_subject),
            }
        }),
        // Classic Outlook is read locally and quietly; no Outlook, or the new one, finds nothing.
        calendar: p.calendar_provider.as_deref() != Some("off"),
        audio_sources: p.audio_source_detection.unwrap_or(true),
        call_context: p.call_context.unwrap_or(true),
        name_one_to_one: p.name_one_to_one_speakers.unwrap_or(true),
        timing: {
            let d = sprk_context::activity::Timing::default();
            sprk_context::activity::Timing {
                merge_general_ms: p
                    .audio_merge_window_seconds
                    .map_or(d.merge_general_ms, |s| s * 1000),
                merge_call_ms: p
                    .call_merge_window_seconds
                    .map_or(d.merge_call_ms, |s| s * 1000),
                min_activity_ms: d.min_activity_ms,
            }
        },
        exclusions: p.audio_source_exclude_patterns.clone(),
        call_poll_ms: p.call_poll_seconds.unwrap_or(15).clamp(5, 120) * 1000,
    })
}

/// The subject of the Outlook meeting that is on now or about to start (SPEC 7.2), if any.
#[cfg(windows)]
fn current_meeting_subject() -> Option<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let now = i64::try_from(now).ok()?;
    sprk_calendar::find(&sprk_calendar::outlook::OutlookCom, now)
        .into_iter()
        .map(|m| m.subject)
        .find(|s| !s.trim().is_empty())
}

#[cfg(not(windows))]
fn context_config(_: &sprk_config::AppPolicy) -> Option<sprk_pipeline::host::ContextConfig> {
    None
}

/// Settings pane: is a model present, and may this PC download one? No network.
#[tauri::command]
fn model_status() -> model_download::ModelStatus {
    model_download::status(&policy())
}

/// Ask the model server whether a newer model exists (network, model index only).
#[tauri::command]
async fn model_check_update(
    state: State<'_, AppState>,
) -> Result<model_download::UpdateInfo, String> {
    if state.busy() {
        return Err("End the current session before checking for model updates.".into());
    }
    let p = policy();
    tauri::async_runtime::spawn_blocking(move || model_download::check_now(&p))
        .await
        .map_err(|_| "The check was interrupted.".to_string())?
}

/// "Download model": fetch and install the default model. Progress arrives as `model-download`.
#[tauri::command]
fn model_download(app: AppHandle, state: State<AppState>) -> Result<(), String> {
    let running = state.busy();
    if running {
        return Err("End the current session before downloading a model.".into());
    }
    model_download::start_install(app, policy())
}

/// Settings: the speed check's result for this model on this PC (SPEC 16.8a). No loading.
#[tauri::command]
fn speed_status() -> speed::SpeedStatus {
    speed::status()
}

/// Settings "Check again": time the model at a couple of thread counts and keep the best.
/// Refused during a session; the warm model reloads with the new choice afterwards.
#[tauri::command]
async fn speed_check(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<speed::SpeedStatus, String> {
    if state.busy() {
        return Err("End the transcript first, then check the speed.".into());
    }
    tauri::async_runtime::spawn_blocking(|| speed::run(env!("CARGO_PKG_VERSION")))
        .await
        .map_err(|_| "The check was interrupted.".to_string())??;
    warm::ensure(&app);
    Ok(speed::status())
}

/// Ask Sprk model: which packs are on this PC, and may this PC download one? No network.
#[tauri::command]
fn assistant_model_status() -> model_download::AssistantModelStatus {
    model_download::assistant_status(&policy())
}

/// Ask whether a newer Ask Sprk model exists for `tier` (network, model index only).
#[tauri::command]
async fn assistant_model_check(
    state: State<'_, AppState>,
    tier: String,
) -> Result<model_download::UpdateInfo, String> {
    if state.busy() {
        return Err("End the current session before checking for model updates.".into());
    }
    let p = policy();
    tauri::async_runtime::spawn_blocking(move || model_download::assistant_check_now(&p, &tier))
        .await
        .map_err(|_| "The check was interrupted.".to_string())?
}

/// "Download Ask Sprk model" for `tier`. Progress arrives as `assistant-model-download`.
#[tauri::command]
fn assistant_model_download(
    app: AppHandle,
    state: State<AppState>,
    tier: String,
) -> Result<(), String> {
    let running = state.busy();
    if running {
        return Err("End the current session before downloading a model.".into());
    }
    model_download::assistant_start_install(app, policy(), tier)
}

/// Settings pane: update mode, channel and source, and which of them policy locks. No network.
#[tauri::command]
fn update_status() -> updater::UpdateStatus {
    updater::status(&policy())
}

/// Ask the release source whether a newer build exists on the chosen channel.
#[tauri::command]
async fn update_check(state: State<'_, AppState>) -> Result<updater::UpdateInfo, String> {
    if state.busy() {
        return Err("End the transcript first, then check for updates.".into());
    }
    let p = policy();
    tauri::async_runtime::spawn_blocking(move || updater::check_now(&p))
        .await
        .map_err(|_| "The check was interrupted.".to_string())?
}

/// Save the user's channel, source or mode. Anything policy locks is refused.
#[tauri::command]
fn update_set(
    channel: Option<String>,
    repo_url: Option<String>,
    mode: Option<String>,
) -> Result<(), String> {
    updater::set_choice(&policy(), channel, repo_url, mode)
}

/// "Update now": download and verify, then install when the app closes. Never mid-session.
#[tauri::command]
async fn update_install(state: State<'_, AppState>) -> Result<Option<String>, String> {
    if state.busy() {
        return Err("End the transcript first, then update.".into());
    }
    let p = policy();
    let v = tauri::async_runtime::spawn_blocking(move || updater::fetch_update(&p))
        .await
        .map_err(|_| "The update was interrupted.".to_string())??;
    if v.is_some() {
        updater::request_install();
    }
    Ok(v)
}

/// "Update now": refuse mid-session, download and verify with progress in Settings, then close
/// SprkNotes and hand over to the installer, which shows its own progress and starts the app
/// again when it is done. Returns None when this is already the newest version.
#[tauri::command]
async fn update_now(app: AppHandle, state: State<'_, AppState>) -> Result<Option<String>, String> {
    let p = policy();
    updater::can_update_now(&p)?;
    if state.busy() {
        return Err("End the transcript first, then update.".into());
    }
    let a = app.clone();
    let v = tauri::async_runtime::spawn_blocking(move || {
        let mut last: Option<u8> = None;
        updater::fetch_update_with(&p, &mut |done, total| {
            let pct = sprk_update::percent(done, total);
            if pct != last {
                last = pct;
                let _ = a.emit(
                    "app-update-progress",
                    updater::UpdateProgress {
                        stage: "download",
                        percent: pct,
                    },
                );
            }
        })
    })
    .await
    .map_err(|_| "The update was interrupted.".to_string())??;
    let Some(v) = v else {
        return Ok(None);
    };
    // A session may have started while the download ran.
    if state.busy() {
        updater::request_install();
        return Err(
            "A transcript started, so the update installs when you close SprkNotes.".into(),
        );
    }
    let _ = app.emit(
        "app-update-progress",
        updater::UpdateProgress {
            stage: "install",
            percent: None,
        },
    );
    if !updater::install_and_relaunch() {
        updater::request_install();
        return Err(
            "The installer did not start. The update installs when you close SprkNotes.".into(),
        );
    }
    // Leave a moment for the window to show "Installing", then close for the installer.
    let a = app.clone();
    std::thread::spawn(move || {
        a.state::<assistant::Assistant>().shutdown();
        std::thread::sleep(std::time::Duration::from_millis(600));
        a.exit(0);
    });
    Ok(Some(v))
}

fn emit_phase(app: &AppHandle, phase: &'static str, model: Option<String>) {
    let _ = app.emit(event::PHASE, Phase { phase, model });
}

/// Async so Tauri runs it off the main thread: loading the model takes a moment and must not
/// freeze the window. The phase event lets the UI say what is happening.
#[tauri::command]
async fn start_session(app: AppHandle, name: String) -> Result<(), String> {
    emit_phase(&app, "loading", models::active_display_name());
    let a = app.clone();
    let r = tauri::async_runtime::spawn_blocking(move || start_session_blocking(a, name, None))
        .await
        .map_err(|_| "Could not start the session.".to_string())
        .and_then(|r| r);
    emit_phase(&app, "idle", None);
    r
}

/// Library "Continue transcribing": a new session that appends to an existing transcript.
#[tauri::command]
async fn continue_session(app: AppHandle, path: String) -> Result<(), String> {
    let file = library::checked(&app, &path)?;
    emit_phase(&app, "loading", models::active_display_name());
    let a = app.clone();
    let r = tauri::async_runtime::spawn_blocking(move || {
        start_session_blocking(a, String::new(), Some(file))
    })
    .await
    .map_err(|_| "Could not continue the session.".to_string())
    .and_then(|r| r);
    emit_phase(&app, "idle", None);
    r
}

fn start_session_blocking(
    app: AppHandle,
    name: String,
    continue_from: Option<PathBuf>,
) -> Result<(), String> {
    let events = Arc::new(TauriEvents(app.clone()));
    app.state::<AppState>().start(|devices| {
        app.state::<assistant::Assistant>().clear();
        // The model is chosen now and never swapped mid-session. It is usually loaded already
        // (Instant Start, SPEC 4.6); if not, capture starts now and the engine follows.
        let policy = policy();
        speed::call_off();
        let (engine_label, engine) = app.state::<warm::Warm>().for_session()?;
        let engine = custom_words::apply_source(engine, custom_words::in_force(&policy));
        let make_vad = models::load_vad()?;
        Ok(Launch {
            params: StartParams {
                root: transcripts_root(&app, &policy)?,
                name,
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                engine_label,
                commit: commit_config(&policy),
                continue_from,
            },
            engine,
            make_vad,
            make_backend: Box::new(move || {
                Box::new(Preferred::new(CpalBackend::default(), devices)) as Box<dyn Backend>
            }),
            events,
            context: context_config(&policy),
        })
    })
}

#[tauri::command]
fn pause_session(state: State<AppState>) -> Result<(), String> {
    state.pause()
}

#[tauri::command]
fn resume_session(state: State<AppState>) -> Result<(), String> {
    state.resume()
}

/// Drop a mark into the live transcript at this moment.
#[tauri::command]
fn mark_session(state: State<AppState>) -> Result<(), String> {
    state.mark()
}

/// Save a short typed note into the live transcript at this moment.
#[tauri::command]
fn note_session(state: State<AppState>, text: String) -> Result<(), String> {
    state.note(&text)
}

#[tauri::command]
fn rename_session(state: State<AppState>, name: String) -> Result<(), String> {
    state.rename(&name)
}

#[tauri::command]
fn set_source(state: State<AppState>, source: String, on: bool) -> Result<(), String> {
    state.set_source(source_of(&source)?, on)
}

/// Devices a source can be switched to (Settings): microphones, or speakers that are looped back.
#[tauri::command]
fn list_devices(source: String) -> Result<Vec<String>, String> {
    use sprk_audio::live::Backend as _;
    Ok(CpalBackend::default().devices(source_of(&source)?))
}

/// Pick the device for a source, or None for the system default. Takes effect within a second,
/// also mid-session (a "Source changed" line is written then).
#[tauri::command]
fn set_device(state: State<AppState>, source: String, name: Option<String>) -> Result<(), String> {
    state.set_device(source_of(&source)?, name)
}

/// End the session and wait for the file to be finalized. Blocks: never call it on the main
/// thread. The session thread's last status update is marshalled to the main thread (tray, mini),
/// so a main-thread join deadlocks (the Linux "Not Responding" hang).
pub(crate) fn end_session_blocking(state: &AppState) -> Result<(), String> {
    state.end()
}

/// End the session and finalize the file, then let the assistant name it if nothing better did
/// (a meeting, a Teams call, or the person). The naming runs on a thread of its own, so End
/// never waits for the model.
pub(crate) fn end_and_name(app: &AppHandle) -> Result<(), String> {
    let path = app.state::<AppState>().end_with_path()?;
    if let Some(path) = path {
        // Snapshot synchronously before returning so a quickly started next session cannot clear
        // the lines before the naming thread reads them.
        let snapshot = app.state::<assistant::Assistant>().snapshot();
        let app = app.clone();
        std::thread::spawn(move || {
            let _ = app
                .state::<assistant::Assistant>()
                .name_finished(&app, &path, snapshot);
        });
    }
    Ok(())
}

/// Async so Tauri runs it off the main thread; the join happens on a blocking-pool thread.
#[tauri::command]
async fn end_session(app: AppHandle) -> Result<(), String> {
    emit_phase(&app, "ending", None);
    let a = app.clone();
    let r = tauri::async_runtime::spawn_blocking(move || end_and_name(&a))
        .await
        .map_err(|_| "Could not end the session.".to_string())
        .and_then(|r| r);
    emit_phase(&app, "idle", None);
    r
}

/// The overlay sizes its window to its content (logical pixels). `flipped` says the caption
/// drawer is above the pill, so the window grows upward and the pill stays put.
#[tauri::command]
fn mini_resize(app: AppHandle, width: f64, height: f64, flipped: bool) {
    shell::resize_mini(&app, width, height, flipped);
}

/// Whether the caption drawer currently sits above the pill.
#[tauri::command]
fn mini_flipped(app: AppHandle) -> bool {
    shell::mini_flipped(&app)
}

/// Throwback Mode on or off: swaps the tray and window icons.
#[tauri::command]
fn set_brand(app: AppHandle, throwback: bool) {
    shell::set_brand(&app, throwback);
}

/// Which live captions the overlay wants: on or off, and whether to include "Me".
#[tauri::command]
fn set_captions(app: AppHandle, on: bool, me: bool) {
    shell::set_captions(&app, on, me);
}

/// Whether "Start a transcript?" is up in the mini, and which apps it is about (SPEC 8.3a).
#[tauri::command]
fn mic_prompt_pending(app: AppHandle) -> shell::MicAsk {
    shell::mic_prompt_state(&app)
}

/// The background shortcut (SPEC 8.6): on or off, and its keys ("Ctrl+Alt+S"). Returns the keys
/// as registered; errors with "invalid", "taken", "failed" or "unsupported".
#[tauri::command]
fn set_hotkey(app: AppHandle, enabled: bool, keys: String) -> Result<String, String> {
    hotkey::set(&app, enabled, &keys)
}

/// Settings for "Start a transcript?": on or off, and the apps not to ask about.
#[tauri::command]
fn set_mic_prompt(app: AppHandle, enabled: bool, skipped: Vec<String>) {
    shell::set_mic_prompt(&app, enabled, skipped);
}

/// The answer to "Start a transcript?": Start begins a session, Dismiss takes it down.
#[tauri::command]
fn mic_prompt_answer(app: AppHandle, start: bool) {
    shell::answer_mic_prompt(&app, start);
}

/// Bring the main window back (also hides the mini controller).
#[tauri::command]
fn open_app(app: AppHandle) {
    shell::open_main(&app);
}

/// Wayland will not let a window place itself or stay on top, which the overlay needs. Run through
/// XWayland unless the user opts out with SPRKNOTES_WAYLAND=1 or sets GDK_BACKEND themselves.
#[cfg(target_os = "linux")]
fn prefer_x11() {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let chosen = std::env::var_os("GDK_BACKEND").is_some()
        || std::env::var_os("SPRKNOTES_WAYLAND").is_some();
    if wayland && !chosen {
        std::env::set_var("GDK_BACKEND", "x11");
    }
}

#[cfg(windows)]
fn disable_crash_dumps() {
    use windows::Win32::System::ErrorReporting::{
        WerSetFlags, WER_FAULT_REPORTING, WER_FAULT_REPORTING_DISABLE_SNAPSHOT_CRASH,
        WER_FAULT_REPORTING_NO_UI,
    };
    // SAFETY: process-wide WER opt-out so crash dumps holding in-memory PHI are never collected.
    unsafe {
        let _ = WerSetFlags(WER_FAULT_REPORTING(
            WER_FAULT_REPORTING_NO_UI | WER_FAULT_REPORTING_DISABLE_SNAPSHOT_CRASH,
        ));
    }
}

fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    disable_crash_dumps();
    #[cfg(target_os = "linux")]
    prefer_x11();
    // Used by scripts/release.ps1 to check every artifact reports the same version.
    if std::env::args().any(|a| a == "--version") {
        // A Windows-subsystem build may have no stdout; never panic over that.
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "SprkNotes {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // The SYSTEM scheduled task of a per-machine install runs this: no window, exits when done.
    if std::env::args().any(|a| a == "--update") {
        updater::run_headless(&policy());
        return Ok(());
    }
    // Panic messages can carry text from anywhere: report only where it happened (CLAUDE.md rule 4).
    // The session thread closes its transcript as interrupted on its own.
    std::panic::set_hook(Box::new(|info| {
        if let Some(l) = info.location() {
            eprintln!("panic at {}:{}", l.file(), l.line());
        }
    }));
    tauri::Builder::default()
        // Must be the first plugin. A second launch (shortcut, Start menu, .desktop entry) exits
        // here and the running copy restores its window, the same path as the tray click.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            shell::open_main(app);
        }))
        .manage(AppState::default())
        .manage(assistant::Assistant::new())
        .manage(shell::Shell::default())
        .manage(warm::Warm::default())
        .setup(|app| {
            note_policy_file();
            shell::init(app.handle())?;
            model_download::launch_check(app.handle().clone(), policy());
            updater::launch_check(app.handle().clone(), policy());
            app.state::<assistant::Assistant>()
                .start_idle_timer(app.handle().clone());
            warm::start_idle_timer(app.handle().clone());
            mic_watch::start(app.handle().clone());
            retention::start(app.handle().clone());
            // Instant Start: check the speed if needed, then load the model in the background.
            warm::prepare(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match window.label() {
            "main" => shell::on_main_event(window.app_handle(), event),
            "mini" => shell::on_mini_event(window.app_handle(), event),
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            app_version,
            start_session,
            pause_session,
            resume_session,
            end_session,
            rename_session,
            mark_session,
            note_session,
            set_source,
            list_devices,
            set_device,
            mini_resize,
            mini_flipped,
            set_captions,
            mic_prompt_pending,
            mic_prompt_answer,
            set_mic_prompt,
            set_hotkey,
            set_brand,
            open_app,
            model_status,
            model_check_update,
            model_download,
            speed_status,
            speed_check,
            assistant_model_status,
            assistant_model_check,
            assistant_model_download,
            update_status,
            update_check,
            update_set,
            update_install,
            update_now,
            save_location::save_location_status,
            managed_prefs,
            save_location::save_location_set,
            retention::retention_status,
            retention::retention_set,
            custom_words::custom_words_status,
            custom_words::custom_words_set,
            library::library_open_folder,
            continue_session,
            assistant::assistant_status,
            assistant::assistant_set,
            assistant::assistant_cancel,
            assistant::assistant_run,
            library::library_list,
            library::library_open,
            library::library_close,
            library::library_reveal,
            library::recovery_scan,
            library::recovery_mark,
            library::library_export,
            library::latest_transcript,
            library::summarize,
            library::library_folders,
            library::library_rename,
            library::library_move,
            library::library_delete,
            library::folder_create,
            library::folder_rename
        ])
        .build(tauri::generate_context!())?
        .run(|app, event| {
            // Exit is final: stop any assistant helper, then hand a verified installer to msiexec.
            if let tauri::RunEvent::Exit = event {
                app.state::<assistant::Assistant>().shutdown();
                updater::on_exit(&policy());
            }
        });
    Ok(())
}
