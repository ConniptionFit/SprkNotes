import { describe, expect, it, vi } from "vitest";
import { createKeepAlive, type Env } from "./keepAlive";

function fake() {
  const release = vi.fn(async () => {});
  const request = vi.fn(async () => ({ release }));
  const setActive = vi.fn();
  const env: Env = { bridge: { setActive }, wakeLock: { request } };
  return { env, release, request, setActive };
}

describe("phone keep-alive", () => {
  it("starts the service once per session and the screen lock only while transcribing", async () => {
    const f = fake();
    const k = createKeepAlive(() => f.env);
    k.set(true, true);
    k.set(true, true);
    await Promise.resolve();
    expect(f.setActive).toHaveBeenCalledTimes(1);
    expect(f.setActive).toHaveBeenLastCalledWith(true);
    expect(f.request).toHaveBeenCalledTimes(1);
    k.set(true, false); // paused: service stays, screen may sleep
    expect(f.release).toHaveBeenCalledTimes(1);
    expect(f.setActive).toHaveBeenCalledTimes(1);
    k.set(false, false);
    expect(f.setActive).toHaveBeenLastCalledWith(false);
  });
  it("takes the screen lock again when the page comes back", async () => {
    const f = fake();
    const k = createKeepAlive(() => f.env);
    k.set(true, true);
    await Promise.resolve();
    await Promise.resolve();
    expect(f.request).toHaveBeenCalledTimes(1);
    k.refresh(); // still held: nothing new
    expect(f.request).toHaveBeenCalledTimes(1);
  });
  it("does nothing outside the Android app", () => {
    const k = createKeepAlive(() => ({}));
    expect(() => k.set(true, true)).not.toThrow();
    expect(() => k.set(false, false)).not.toThrow();
  });
  it("survives a refused screen lock", async () => {
    const f = fake();
    f.request.mockRejectedValueOnce(new Error("denied"));
    const k = createKeepAlive(() => f.env);
    expect(() => k.set(true, true)).not.toThrow();
    await Promise.resolve();
  });
});
