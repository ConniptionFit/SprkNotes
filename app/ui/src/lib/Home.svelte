<script lang="ts">
  import type { Snippet } from "svelte";
  import type { HomeMeeting, LibraryEntry } from "./types";
  import { detailText, isNow, tiles, whenText } from "./home";

  let {
    meetings = [],
    recent = [],
    canStart = true,
    busy = false,
    setup,
    onstart,
    onmeeting,
    onresume,
    onopen,
    onlibrary,
  }: {
    /** Today's Outlook meetings; empty hides the tiles. */
    meetings?: HomeMeeting[];
    recent?: LibraryEntry[];
    canStart?: boolean;
    busy?: boolean;
    /** First-run model download card shown when no model is installed yet. */
    setup?: Snippet;
    onstart: () => void;
    onmeeting: (m: HomeMeeting) => void;
    onresume: (e: LibraryEntry) => void;
    onopen: (e: LibraryEntry) => void;
    onlibrary: () => void;
  } = $props();

  const now = Math.floor(Date.now() / 1000);
  const shown = $derived(tiles(meetings, now));
  const off = $derived(!canStart || busy);
</script>

<section class="home">
  {#if !canStart && setup}
    <div class="card">
      <h2>One quick step first</h2>
      <p>SprkNotes needs a transcription model to turn speech into text.</p>
      {@render setup()}
    </div>
  {/if}

  <div class="card hero">
    <div>
      <h2>Start a new transcript</h2>
      <p>Picks up your microphone and computer sound. Nothing is saved as audio.</p>
    </div>
    <button class="primary" onclick={onstart} disabled={off} title={canStart ? undefined : "Download the transcription model first"}>
      <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M6 4l10 6-10 6z" fill="currentColor" stroke="none" /></svg>
      Start new transcript
    </button>
  </div>

  {#if shown.length > 0}
    <div>
      <h3>Today's meetings</h3>
      <div class="grid">
        {#each shown as m (m.id)}
          {@const live = isNow(m, now)}
          <div class="card tile" class:now={live}>
            <span class="when">{whenText(m, now)}</span>
            <b>{m.subject}</b>
            <small>{detailText(m)}</small>
            <div><button class:primary={live} class="small" onclick={() => onmeeting(m)} disabled={off}>Transcribe this</button></div>
          </div>
        {/each}
      </div>
    </div>
  {/if}

  {#if recent.length > 0}
    <div>
      <h3>Recent transcripts</h3>
      <ul class="card list">
        {#each recent as e (e.path)}
          <li>
            <div>
              <b>{e.title || e.name}</b>
              <small>{[e.date, e.duration, e.status].filter(Boolean).join(" · ")}</small>
            </div>
            <div class="acts">
              <button class="small" onclick={() => onopen(e)}>Open</button>
              <button class="small primary" onclick={() => onresume(e)} disabled={off}>Resume</button>
            </div>
          </li>
        {/each}
      </ul>
      <button class="link" onclick={onlibrary}>See everything in Library</button>
    </div>
  {/if}
</section>

<style>
  .home { display: flex; flex-direction: column; gap: 1.25rem; flex: 1; min-height: 0; overflow-y: auto; }
  h2 { margin: 0; font-size: 1.2rem; font-weight: 650; }
  h3 { margin: 0 0 0.6rem; font-size: 0.85rem; font-weight: 600; color: var(--muted); letter-spacing: 0.02em; }
  p { margin: 0.2rem 0 0; color: var(--muted); }
  .card { background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius); box-shadow: var(--shadow); padding: 1rem 1.1rem; }
  .hero { display: flex; align-items: center; justify-content: space-between; gap: 1rem; flex-wrap: wrap; padding: 1.4rem 1.5rem; }
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(14rem, 1fr)); gap: 0.8rem; }
  .tile { display: flex; flex-direction: column; gap: 0.35rem; }
  .tile.now { border-color: var(--accent); background: var(--accent-soft); }
  .when { color: var(--accent); font-weight: 650; font-size: 0.85rem; }
  small { color: var(--muted); }
  .list { list-style: none; margin: 0; padding: 0.3rem 1.1rem; }
  .list li { display: flex; align-items: center; justify-content: space-between; gap: 1rem; padding: 0.7rem 0; border-top: 1px solid var(--border); }
  .list li:first-child { border-top: 0; }
  .list li > div:first-child { display: flex; flex-direction: column; min-width: 0; }
  .acts { display: flex; gap: 0.5rem; flex: none; }
  button { display: inline-flex; align-items: center; gap: 0.5rem; justify-content: center; padding: 0.65rem 1.4rem; border-radius: 999px; border: 1px solid var(--border); background: transparent; color: var(--text); font-weight: 600; white-space: nowrap; }
  button:hover:not(:disabled) { background: var(--surface-2); }
  button.small { padding: 0.4rem 0.9rem; font-size: 0.9rem; }
  button.primary { background: var(--accent); color: var(--on-accent); border-color: transparent; box-shadow: var(--shadow); }
  button.primary:hover:not(:disabled) { background: var(--accent-hover); }
  button:disabled { opacity: 0.5; box-shadow: none; }
  button.link { border: 0; background: none; color: var(--muted); padding: 0.5rem 0; font-weight: 500; }
  svg { width: 1rem; height: 1rem; }
</style>
