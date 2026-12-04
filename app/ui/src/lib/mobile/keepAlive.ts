// Keeps a transcript going when the phone's screen turns off or the app is in the background.
// Android only lets an app use the microphone in the background if it shows a foreground service
// (a small ongoing notification), so MainActivity exposes `SprkAndroid` and we switch it on while
// a session is open. While lines are actually being transcribed we also ask the screen to stay on,
// so the phone does not lock mid-conversation. Both are no-ops outside the Android app.

export interface AndroidBridge {
  setActive(active: boolean): void;
}

interface WakeLockLike {
  released?: boolean;
  addEventListener?(type: "release", listener: () => void): void;
  release(): Promise<void>;
}

export interface Env {
  bridge?: AndroidBridge;
  wakeLock?: { request(type: "screen"): Promise<WakeLockLike> };
}

export function currentEnv(): Env {
  const w = globalThis as unknown as { SprkAndroid?: AndroidBridge };
  const nav = typeof navigator === "undefined" ? undefined : (navigator as unknown as { wakeLock?: Env["wakeLock"] });
  return { bridge: w.SprkAndroid, wakeLock: nav?.wakeLock };
}

/** `session` is true while a session is open (transcribing or paused); `screen` only while transcribing. */
export function createKeepAlive(getEnv: () => Env = currentEnv) {
  let lock: WakeLockLike | null = null;
  let wantScreen = false;
  let serviceOn = false;
  let asking = false;

  async function takeLock() {
    if ((lock && !lock.released) || asking || !wantScreen) return;
    if (lock?.released) lock = null;
    asking = true;
    try {
      const l = await getEnv().wakeLock?.request("screen");
      if (!l) return;
      if (wantScreen && (!lock || lock.released)) {
        lock = l;
        l.addEventListener?.("release", () => {
          if (lock === l) lock = null;
        });
      } else {
        await l.release();
      }
    } catch {
      // The screen lock is a convenience; the foreground service is what keeps the microphone.
    } finally {
      asking = false;
    }
  }

  return {
    set(session: boolean, screen: boolean) {
      if (session !== serviceOn) {
        serviceOn = session;
        try {
          getEnv().bridge?.setActive(session);
        } catch {
          // No bridge outside the phone app.
        }
      }
      wantScreen = session && screen;
      if (wantScreen) void takeLock();
      else if (lock) {
        const l = lock;
        lock = null;
        l.release().catch(() => {});
      }
    },
    /** The browser drops a screen lock whenever the page is hidden; take it again on return. */
    refresh() {
      if (wantScreen && (!lock || lock.released)) void takeLock();
    },
  };
}
