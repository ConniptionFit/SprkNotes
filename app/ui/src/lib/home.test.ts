import { describe, expect, it } from "vitest";
import { detailText, isNow, showHome, tiles } from "./home";
import type { HomeMeeting } from "./types";

const m = (id: string, start: number, end: number): HomeMeeting => ({ id, subject: id, start, end, where: "Teams", people: 3 });

describe("showHome", () => {
  it("shows only when idle and nothing is held open", () => {
    expect(showHome("main", "ready", false)).toBe(true);
    expect(showHome("main", "ready", true)).toBe(false);
    expect(showHome("main", "transcribing", false)).toBe(false);
    expect(showHome("library", "ready", false)).toBe(false);
  });
});

describe("tiles", () => {
  it("drops finished meetings, sorts by start and caps the count", () => {
    const all = [m("late", 500, 600), m("over", 0, 50), m("now", 90, 200), m("x", 700, 800), m("y", 900, 950)];
    expect(tiles(all, 100).map((t) => t.id)).toEqual(["now", "late", "x"]);
  });
  it("marks the one in progress", () => {
    expect(isNow(m("a", 10, 20), 15)).toBe(true);
    expect(isNow(m("a", 10, 20), 20)).toBe(false);
  });
});

describe("detailText", () => {
  it("joins place and head count, skipping blanks", () => {
    expect(detailText({ ...m("a", 0, 1), where: "", people: 1 })).toBe("1 person");
    expect(detailText(m("a", 0, 1))).toBe("Teams · 3 people");
  });
});
