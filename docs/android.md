# SprkNotes for Android

> **Status: alpha.** A signed APK for 64-bit Arm phones is published with every alpha release, first tuned for the
> Google Pixel 11 Pro XL (John's phone). It has not been through a company pilot, so treat it as a test build: the
> Library, the Light model tier and downloads that finish in the background are still to come
> ([ADR-015](adr/015-android.md)). Install steps are [just below](#install-on-your-pixel-alpha).

SprkNotes for Android is the same Rust and Tauri app as the Windows version, built for phones (Google Pixel and
Samsung Galaxy).
Transcription runs on the phone only. Nothing leaves the device except model and app downloads.

## At a glance
| | |
|---|---|
| Phones | Android 7.0 (API 24) or newer, 64-bit Arm (arm64-v8a). Tuned first for the Pixel 11 Pro XL; Pixel and Samsung Galaxy phones from the last several years qualify. 8 GB of RAM or more is recommended for the default model. |
| App size | 45.5 MB (unsigned arm64 release, measured 2026-11-27 with the speech engine). Android keeps the native libraries uncompressed inside the APK so the phone runs them in place and nothing extra is unpacked at install. CI prints the size on every build. |
| Models | Downloaded separately, never inside the app: Parakeet (about 460 MB download) on phones with 8 GB RAM or more that pass a short self-check, Whisper base.en (154 MB) on the rest. |
| Audio source | The phone's microphone only (built-in, wired or Bluetooth). Android does not let apps capture other apps' call audio, so there is no Me and Others split and no speaker labels. |
| Look | Conversation layout, dark by default, the same font, icons and sound meter as the desktop app. |
| Distribution | Alpha: a signed APK on the [Releases page](https://github.com/ConniptionFit/SprkNotes/releases), installed by hand. Company phones: pushed by your MDM or as a managed Google Play private app, never the public Play Store. |
| While you talk | A small "SprkNotes is transcribing" notification stays up, which lets Android keep the microphone running with the screen off. The screen also stays on while lines are coming in, and sleeps when you pause. |
| Large phones | Lines and Settings stop at an easy reading width in landscape and stay clear of the camera cut-out and rounded corners. The Back gesture closes Settings instead of leaving the app. The app is built for the 16 KB memory pages current Pixel phones can use. |

## What a phone can and cannot do
Android lets an app use the microphone and nothing else of a call, so some desktop features do not exist on a phone:

| Desktop feature | On the phone |
|---|---|
| Computer sound (the other side of a call) | **Not possible.** Android blocks apps from capturing other apps' call audio. The phone hears its microphone only, so for a call put it on speaker or sit it next to the people talking. |
| Me and Others, speaker names | **Not available.** One microphone cannot tell people apart reliably, so lines carry a time and no name. |
| Naming transcripts from Outlook, Teams or audio sources | **Not available.** Name the session yourself in the box at the top. |
| Tray icon, pop-out captions, keyboard shortcut, "Start a transcript?" offer | **Not available.** The ongoing notification and the Start button replace them. |
| Library of past transcripts, Summarize, Ask Sprk | **Not built yet.** Transcripts are saved on the phone; the Library comes next. |
| Transcribing with the screen off | **Works** while the "transcribing" notification is showing. |

## Install on your Pixel (alpha)
You need a Pixel (or any Android 7 or newer, 64-bit phone) and Wi-Fi for the one-time model download.

1. **Download the APK on the phone.** Open the [Releases page](https://github.com/ConniptionFit/SprkNotes/releases) in
   Chrome. Choose the newest release marked **Pre-release** (the alpha channel, for example `0.2.0-alpha.17`). Under
   **Assets**, tap `SprkNotes_<version>_arm64.apk`. Tap **Download** if Chrome warns that this type of file can harm your
   device: it is the usual message for any app outside Google Play.
2. **Allow the install once.** Open the downloaded file (the Chrome download notification, or **Files**, **Downloads**).
   Android says it can't install unknown apps from Chrome (or Files). Tap **Settings**, turn on **Allow from this
   source**, press Back, and tap **Install**.
3. **Play Protect may warn.** If you see "App blocked to protect your device" or "Unknown developer", tap **More
   details**, then **Install anyway**. SprkNotes is not on Google Play, so Play Protect has not seen it.
4. **Turn the permission off again.** Settings, Apps, Special app access, Install unknown apps, Chrome, off.
5. **First start.** Open SprkNotes. Allow the **microphone** and **notifications** when asked. Under **Get the speech
   model**, tap **Download** (about 480 MB, once, Wi-Fi) and keep SprkNotes on screen until it finishes.
6. Tap **Start** and talk. Lines appear as bubbles. Lock the phone or switch apps: the "SprkNotes is transcribing"
   notification stays and transcribing carries on. Open the app and tap **End** when you are done.

**Check the file (optional).** Each release has a `.sha256` file beside the APK. On a computer:
`sha256sum SprkNotes_<version>_arm64.apk` (Windows: `Get-FileHash .\SprkNotes_<version>_arm64.apk -Algorithm SHA256`)
and compare it with the number in that file.

**Updating.** Download the next alpha's APK and install it the same way: it installs over the old one and keeps your
model and transcripts, because every release is signed with the same key. (An APK from a debug build in CI uses a
throwaway key: uninstall it first.) There is no in-app updater on the phone yet.

**If it does not work.** Tap **Start** and nothing happens: Settings, Apps, SprkNotes, Permissions, Microphone, **Allow
only while using the app**. No notification: Permissions, Notifications, allow. The line stops when the screen turns off:
Settings, Apps, SprkNotes, Battery, **Unrestricted**.

## Installing on a managed phone (planned)
This is how IT will install SprkNotes on company phones once a release exists.

1. **Get the release.** Each release on the [Releases page](https://github.com/ConniptionFit/SprkNotes/releases)
   carries a signed `SprkNotes_<version>_arm64.apk` and a SHA-256 checksum. Check the file before uploading it:
   `Get-FileHash .\SprkNotes_<version>_arm64.apk -Algorithm SHA256` (or `sha256sum` on Linux and macOS).
2. **Add it to your MDM as a private app.** Use one of these, whichever your fleet supports:
   - your MDM's own private app (APK) upload, or
   - a managed Google Play private app published to your organization only, or
   - Samsung Knox Manage on Galaxy phones.

   Whether NinjaOne can push a private APK to Samsung phones is still being confirmed (ADR-015 open item 2).
3. **Grant the microphone permission** in the app's policy so people are not prompted, or let each person allow it on
   first start. SprkNotes will ask for the microphone only; it needs no contacts, storage, location or phone permissions.
4. **Provide the model.** Either let people press **Download** on the main screen (needs https access to the model host
   or your mirror), or push the `.sprkmodel` pack with the MDM so phones never download it. Admin settings such as
   blocking model downloads will follow the same names as the [desktop policy keys](deployment.md#registry-policy),
   delivered as Android managed configuration.
5. **Assign it** to the people or groups who should have it. Updates go out the same way, through the MDM.

## Installing on one phone
Follow [Install on your Pixel (alpha)](#install-on-your-pixel-alpha); on a Samsung phone the file manager is **My Files**.
Company phones often block installs from unknown sources; use the managed path above for those.

## First start
1. Open SprkNotes and allow the microphone.
2. If no model was pushed, the main screen shows **Get the speech model**. Press **Download** (about 480 MB, once;
   use Wi-Fi and keep SprkNotes open until it finishes). The download is checked against its checksums exactly as on
   the desktop ([ADR-005](adr/005-model-download.md)). When your admin blocks model downloads, the card says so instead.
3. Press **Start**. Lines appear as people speak.

Planned: the app will read the phone's hardware and run a 3-second self-check, then pick the Full or Light model tier
and the number of threads. Today every phone gets the Full tier (Parakeet).

## Where things live
| What | Where |
|---|---|
| Transcripts (`.md` and a `.jsonl` sidecar) | The app's private storage on the phone; shared only when you choose **Share** |
| Models | The app's private storage; removed when the app is uninstalled |
| Audio | Never stored |

## Remove
Long-press SprkNotes, **Uninstall**, or remove the assignment in your MDM. Uninstalling removes the app, its models and
its private storage. Share or export any transcript you need to keep first.

## Testing on your own phone
Most people should install the signed release APK ([above](#install-on-your-pixel-alpha)). A debug APK is for people
changing the app: build one yourself (below) or get one from CI.
A maintainer gets one by running the **Android** workflow by hand (Actions, Android, Run workflow) with **test_apk**
on: the run page then offers `SprkNotes-debug-arm64-<commit>` as a download for 7 days. It is a zip holding
`app-universal-debug.apk`. The repository is public, so anyone signed in to GitHub can download it. A debug APK is signed with Android's throwaway debug key, so it installs on any arm64 phone but cannot be updated
by a signed release later: uninstall it first when a real release arrives.

**Install it**
1. Get `app-universal-debug.apk` onto the phone (USB, or download it on the phone).
2. Either open it from **My Files** and allow installs from that app when Android asks (turn it off again afterwards),
   or install over USB with `adb install -r app-universal-debug.apk` (needs **Developer options** and **USB debugging**).
3. Google Play Protect may warn that the app is from an unknown developer. Choose **More details**, then
   **Install anyway**. Company phones often block this; use a personal test phone.

**First run**
1. Open SprkNotes and allow the microphone.
2. Under **Get the speech model**, press **Download** (about 480 MB, once). Use Wi-Fi and keep SprkNotes on screen until
   it finishes: if Android closes the app in the background, the download stops and you press **Download** again.
3. Press **Start** and talk. Lines appear as bubbles with a time and no speaker name.

**What works** (also in the release APK): the conversation screen, the microphone and its device menu, Start, Pause, Resume and End, live
lines, the Line wave meter, the session name, Theme in Settings, and transcripts saved to the app's private storage.

**Not built yet:** the Library (past transcripts cannot be listed, opened or shared on the phone yet), the Light model
for phones under 8 GB of RAM (every phone gets Parakeet, so older phones may be slow or run short of memory), the
hardware self-check, downloads that keep going in the background (keep the app open while the model downloads), an
in-app updater, and admin settings through managed configuration. **Not yet checked on a real Pixel 11 Pro XL:** the
screen-off notification, landscape and Back gesture were built from Android's documented behavior and run in CI only.
A debug build also runs the app's own code unoptimized, so it can feel slower than a release build will.

## Test builds (developers)
Every change to the repository builds an arm64 debug APK in CI (the **Android** workflow) to prove the shared crates
and the app build for phones. CI does not upload or publish it. To build and install one yourself:

1. Install the Android SDK and NDK, Java 17, Node 22 and Rust with the `aarch64-linux-android` target, then the Tauri
   CLI: `cargo install tauri-cli --version '^2' --locked`.
2. Set `ANDROID_HOME` to the SDK and `NDK_HOME` to the NDK folder.
3. Fetch the speech engine libraries (arm64 only, two files) and point the build at them. Without this the build
   downloads the whole sherpa-onnx Android archive and copies extra libraries into the APK.
   ```bash
   bash scripts/fetch-sherpa.sh android-arm64
   export SHERPA_ONNX_LIB_DIR="$(bash scripts/fetch-sherpa.sh --print android-arm64)"
   ```
4. Build:
   ```bash
   (cd app/ui && npm ci)
   cd app
   cargo tauri android build --debug --apk --target aarch64 --ci
   ```
   The Android project is kept in `app/src-tauri/gen/android`, so there is no `init` step. Do not run
   `cargo tauri android init` over it: that would drop the microphone permission. The APK lands in
   `app/src-tauri/gen/android/app/build/outputs/apk/universal/debug/`.
5. On the phone, turn on **Developer options** and **USB debugging**, connect it, and run
   `adb install -r app-universal-debug.apk`. Or run `cargo tauri android dev` to build, install and open it in one step.

A debug APK is about 256 MB because it keeps debug symbols; the release APK is 45.5 MB (both measured in CI on
2026-11-27). Debug builds are for testing only and must not be given to staff.

## More
- [ADR-015](adr/015-android.md): why one shared Rust app, how device tuning works, and what is still open.
- [Install](install.md) and [Deployment](deployment.md) for the Windows and Linux apps.
