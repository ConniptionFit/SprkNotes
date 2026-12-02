import type { HomeMeeting, Status } from "./types";

/** Home shows when nothing is running and no transcript is being held open on screen. */
export function showHome(view: string, status: Status, held: boolean): boolean {
  return view === "main" && status === "ready" && !held;
}

/** Meetings still worth a tile (not over), soonest first, at most `max`. */
export function tiles(all: HomeMeeting[], now: number, max = 3): HomeMeeting[] {
  return all
    .filter((m) => m.end > now)
    .sort((a, b) => a.start - b.start)
    .slice(0, max);
}

export const isNow = (m: HomeMeeting, now: number) => m.start <= now && now < m.end;

function clock(epoch: number): string {
  return new Date(epoch * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

export function whenText(m: HomeMeeting, now: number): string {
  const range = `${clock(m.start)} to ${clock(m.end)}`;
  return isNow(m, now) ? `Happening now · ${range}` : range;
}

export function detailText(m: HomeMeeting): string {
  const people = m.people > 0 ? `${m.people} ${m.people === 1 ? "person" : "people"}` : "";
  return [m.where, people].filter(Boolean).join(" · ");
}
