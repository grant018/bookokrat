<script lang="ts" module>
  // Ids must stay unique across panels: a late answer to an earlier lookup is
  // recognised by its id and dropped.
  let lastId = Date.now();
</script>

<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { api, type LookupTarget } from './api';
  import { prefs } from './prefs.svelte';
  import { SmoothScroller } from './scroller';

  let {
    query,
    targets,
    context,
    language,
    focused,
    onclose,
    onflash,
    onfocus,
  }: {
    query: string;
    /** Named targets from config.yaml; empty means the single lookup_command runs. */
    targets: LookupTarget[];
    /** The paragraph's text before and after the selection, where known. */
    context: { before: string; after: string } | null;
    language: string | null | undefined;
    focused: boolean;
    onclose: () => void;
    onflash: (text: string, error?: boolean) => void;
    onfocus?: () => void;
  } = $props();

  type Run = {
    id: number;
    label: string;
    state: 'running' | 'done' | 'failed';
    text: string;
    started: number;
    /** How long the answer took, once it has come. */
    ms?: number;
  };

  /** `j`, `k` and `q` drive the panel, so a target starting with one of them
      gets no hotkey, as in the terminal app's picker. */
  const RESERVED = ['j', 'k', 'q'];

  let inside = $derived(targets.filter((t) => !t.opens_window));
  let elsewhere = $derived(targets.filter((t) => t.opens_window));
  let ordered = $derived([...inside, ...elsewhere]);
  let hotkeys = $derived.by(() => {
    const taken = new Set<string>();
    const keys = new Map<string, string>();
    for (const target of targets) {
      const key = [...target.name][0]?.toLowerCase();
      if (key && !RESERVED.includes(key) && !taken.has(key)) {
        taken.add(key);
        keys.set(target.name, key);
      }
    }
    return keys;
  });

  let selected = $state(0);
  let run = $state<Run | null>(null);
  let seconds = $state(0);
  let resultEl = $state<HTMLElement>();
  let groupsEl = $state<HTMLElement>();
  /** The list of targets is cut short, with more below. */
  let more = $state(false);

  function measureList() {
    if (groupsEl) more = groupsEl.scrollTop + groupsEl.clientHeight < groupsEl.scrollHeight - 1;
  }

  $effect(() => {
    if (!groupsEl) return;
    const observer = new ResizeObserver(measureList);
    observer.observe(groupsEl);
    return () => observer.disconnect();
  });

  $effect(() => {
    void selected;
    groupsEl?.querySelector('.target.active')?.scrollIntoView({ block: 'nearest' });
  });
  let scroller: SmoothScroller | undefined;

  $effect(() => {
    if (!resultEl) return;
    scroller = new SmoothScroller(resultEl);
    return () => scroller?.destroy();
  });

  $effect(() => {
    if (run?.state !== 'running') return;
    const started = performance.now();
    seconds = 0;
    const timer = setInterval(() => (seconds = Math.floor((performance.now() - started) / 1000)), 250);
    return () => clearInterval(timer);
  });

  function cancelRunning() {
    if (run?.state === 'running') void api.lookupCancel(run.id);
  }

  async function start(target: LookupTarget | null) {
    const id = ++lastId;
    const inPanel = !target || target.display === 'popup';
    if (inPanel) {
      cancelRunning();
      run = { id, label: target?.name ?? 'Lookup', state: 'running', text: '', started: performance.now() };
      scroller?.jump(0);
    }
    try {
      const outcome = await api.lookupRun(id, target?.name ?? null, query);
      if (outcome.kind === 'launched') {
        onflash(`Launched ${target?.name ?? 'the lookup command'}`);
        // One that opened a window elsewhere is done with the card; one that
        // only plays a sound leaves it up for another look-up.
        if (!run && target?.opens_window) onclose();
      } else if (outcome.kind === 'output' && run?.id === id) {
        run = {
          ...run,
          state: outcome.ok ? 'done' : 'failed',
          text: outcome.text,
          ms: performance.now() - run.started,
        };
      }
    } catch (e) {
      if (!inPanel) onflash(String(e), true);
      else if (run?.id === id) run = { ...run, state: 'failed', text: String(e) };
    }
  }

  function lineStep(): number {
    return resultEl ? parseFloat(getComputedStyle(resultEl).lineHeight) || 24 : 24;
  }

  export function handleKey(token: string) {
    if (token === 'Esc' || token === 'q') {
      onclose();
      return;
    }
    if (!run) {
      // Choosing: the terminal picker's keys.
      if (token === 'j' || token === 'Down') selected = (selected + 1) % ordered.length;
      else if (token === 'k' || token === 'Up') {
        selected = (selected + ordered.length - 1) % ordered.length;
      } else if (token === 'Enter') void start(ordered[selected] ?? null);
      else runHotkey(token.toLowerCase());
      return;
    }
    // Reading an answer: scroll it, or switch target by hotkey.
    const page = (resultEl?.clientHeight ?? 0) / 2;
    if (token === 'j' || token === 'Down') scroller?.by(lineStep() * 2);
    else if (token === 'k' || token === 'Up') scroller?.by(-lineStep() * 2);
    else if (token === 'C-d' || token === 'PageDown') scroller?.by(page);
    else if (token === 'C-u' || token === 'PageUp') scroller?.by(-page);
    else if (token === 'G' || token === 'End') scroller?.to(resultEl?.scrollHeight ?? 0);
    else if (token === 'Home') scroller?.to(0);
    else runHotkey(token.toLowerCase());
  }

  function runHotkey(key: string) {
    const target = targets.find((t) => hotkeys.get(t.name) === key);
    if (target) {
      selected = ordered.indexOf(target);
      void start(target);
    }
  }

  /** The words around the selection, cut to its sentence and then to
      about `room` characters either side, at a word. */
  function around(room: number): { before: string; after: string } | null {
    if (!context) return null;
    const text = context.before + query + context.after;
    const at = context.before.length;
    let start = 0;
    let end = text.length;
    for (const { index, segment } of new Intl.Segmenter(language ?? undefined, { granularity: 'sentence' }).segment(text)) {
      if (index <= at && at < index + segment.length) {
        start = index;
        end = index + segment.length;
        break;
      }
    }
    let before = text.slice(start, at).replace(/\s+/g, ' ').trimStart();
    let after = text.slice(at + query.length, Math.max(end, at + query.length)).replace(/\s+/g, ' ').trimEnd();
    if (!before && !after) return null;
    if (before.length > room) before = '…' + before.slice(-room).replace(/^\S*\s/, '');
    if (after.length > room * 1.4) after = after.slice(0, room * 1.4).replace(/\s\S*$/, '') + '…';
    return { before, after };
  }

  let sentence = $derived(around(64));
  let snippet = $derived(around(18));

  /** Keys of the other look-ups shown here, for the hints. */
  let others = $derived(
    inside
      .filter((t) => t.name !== run?.label)
      .map((t) => hotkeys.get(t.name))
      .filter((key): key is string => Boolean(key))
      .slice(0, 2),
  );

  // ── Showing command output ──────────────────────────────────

  type Line =
    | { kind: 'blank' }
    | { kind: 'head' | 'entry' | 'body'; text: string; indent: number };

  /** Plain output is styled by indent, the convention lookup scripts already
      follow for the terminal app: flush left is a heading, a shallow indent
      an entry, anything deeper the body. */
  function byIndent(text: string): Line[] {
    return text
      .replace(/\s+$/, '')
      .split(/\r?\n/)
      .map((line): Line => {
        const body = line.trimStart();
        if (!body) return { kind: 'blank' };
        const indent = line.length - body.length;
        if (indent === 0) return { kind: 'head', text: body, indent: 0 };
        if (indent <= 5) return { kind: 'entry', text: body, indent: 0 };
        return { kind: 'body', text: body, indent: indent - 6 };
      });
  }

  type Piece = { text: string; style: string };

  const ANSI_TO_BASE16 = [3, 8, 11, 10, 13, 14, 12, 5];

  function ansiColor(codes: number[], at: number): [string | null, number] {
    const colors = prefs.theme.colors;
    const basic = (n: number, bright: boolean) =>
      colors[bright && n === 7 ? 7 : ANSI_TO_BASE16[n]!] ?? null;
    const code = codes[at]!;
    if (code >= 30 && code <= 37) return [basic(code - 30, false), at];
    if (code >= 90 && code <= 97) return [basic(code - 90, true), at];
    if (code === 38 && codes[at + 1] === 2) {
      return [`rgb(${codes[at + 2] ?? 0} ${codes[at + 3] ?? 0} ${codes[at + 4] ?? 0})`, at + 4];
    }
    if (code === 38 && codes[at + 1] === 5) {
      const n = codes[at + 2] ?? 0;
      if (n < 16) return [basic(n % 8, n >= 8), at + 2];
      if (n >= 232) {
        const level = 8 + (n - 232) * 10;
        return [`rgb(${level} ${level} ${level})`, at + 2];
      }
      const channel = (v: number) => (v === 0 ? 0 : 55 + v * 40);
      const c = n - 16;
      return [
        `rgb(${channel(Math.floor(c / 36))} ${channel(Math.floor(c / 6) % 6)} ${channel(c % 6)})`,
        at + 2,
      ];
    }
    return [null, at];
  }

  /** Output that colors itself with terminal escape codes keeps its own styling. */
  function ansiPieces(text: string): Piece[] {
    const pieces: Piece[] = [];
    let bold = false;
    let dim = false;
    let italic = false;
    let underline = false;
    let color: string | null = null;
    const style = () =>
      [
        bold ? 'font-weight:600' : '',
        dim ? 'opacity:0.7' : '',
        italic ? 'font-style:italic' : '',
        underline ? 'text-decoration:underline' : '',
        color ? `color:${color}` : '',
      ]
        .filter(Boolean)
        .join(';');
    // Color changes are kept; cursor movement and other escapes are dropped.
    const escape = /\x1b\[([0-9;]*)m|\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g;
    let last = 0;
    for (const match of text.matchAll(escape)) {
      if (match.index > last) pieces.push({ text: text.slice(last, match.index), style: style() });
      last = match.index + match[0].length;
      if (match[1] === undefined) continue;
      const codes = match[1] === '' ? [0] : match[1].split(';').map(Number);
      for (let i = 0; i < codes.length; i++) {
        const code = codes[i]!;
        if (code === 0) {
          bold = dim = italic = underline = false;
          color = null;
        } else if (code === 1) bold = true;
        else if (code === 2) dim = true;
        else if (code === 3) italic = true;
        else if (code === 4) underline = true;
        else if (code === 22) bold = dim = false;
        else if (code === 23) italic = false;
        else if (code === 24) underline = false;
        else if (code === 39) color = null;
        else {
          const [next, end] = ansiColor(codes, i);
          if (next) color = next;
          i = end;
        }
      }
    }
    if (last < text.length) pieces.push({ text: text.slice(last), style: style() });
    return pieces;
  }

  let hasEscapes = $derived(run ? /\x1b\[/.test(run.text) : false);

  onMount(() => {
    if (targets.length === 0) void start(null);
  });

  onDestroy(cancelRunning);
</script>

{#snippet tile(target: LookupTarget)}
  <button
    class="target"
    class:active={run ? run.label === target.name : ordered[selected] === target}
    title={target.name}
    onclick={() => {
      selected = ordered.indexOf(target);
      void start(target);
    }}
  >
    <span class="name">{target.name}</span>
    {#if target.opens_window}
      <svg class="away" aria-label="Opens elsewhere" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="M4 2.5h5.5V8"></path><path d="M9.5 2.5 2.5 9.5"></path></svg>
    {/if}
    {#if hotkeys.get(target.name)}<span class="key">{hotkeys.get(target.name)}</span>{/if}
  </button>
{/snippet}

{#snippet list()}
  {#if ordered.length > 0}
    <div class="groups" class:more bind:this={groupsEl} onscroll={measureList}>
      {#if inside.length > 0 && elsewhere.length > 0}<span class="label caption">IN THE READER</span>{/if}
      {#each inside as target (target.name)}{@render tile(target)}{/each}
      {#if elsewhere.length > 0}
        {#if inside.length > 0}<span class="label caption">OPENS ELSEWHERE</span>{/if}
        {#each elsewhere as target (target.name)}{@render tile(target)}{/each}
      {/if}
    </div>
  {/if}
{/snippet}

{#snippet words(around: { before: string; after: string } | null)}
  {#if around}
    <p class="context">{around.before}<span class="word">{query}</span>{around.after}</p>
  {/if}
{/snippet}

{#snippet closer()}
  <button class="close" aria-label="Close lookup" onclick={onclose}><kbd>Esc</kbd></button>
{/snippet}

<!-- A click beside the card closes it, as Esc does. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="scrim"
  class:focused
  onpointerdown={(event) => {
    if (event.target === event.currentTarget) onclose();
  }}
>
  <aside
    aria-label="Look up"
    class:focused
    class:answering={run !== null}
    onpointerdown={() => onfocus?.()}
  >
    {#if !run}
      <div class="intro">
        <div class="top">
          <span class="label">LOOK UP</span>
          {@render closer()}
        </div>
        <div class="query" class:long={query.length > 28}>{query}</div>
        {@render words(sentence)}
      </div>
      {@render list()}
      <div class="hints">
        {#if ordered.length > 0}
          <span><kbd>j</kbd><kbd>k</kbd> choose</span>
          <span><kbd>Enter</kbd> run</span>
        {/if}
        <span><kbd>Tab</kbd> back to the text</span>
      </div>
    {:else}
      <div class="rail">
        <div class="intro">
          <span class="label">LOOK UP</span>
          <div class="query" class:long={query.length > 20}>{query}</div>
          {@render words(snippet)}
        </div>
        {@render list()}
      </div>
      <div class="pane">
        <div class="pane-top">
          <span class="label accent">{run.label.toUpperCase()}</span>
          <span class="status">
            {#if run.state === 'running'}Asking… {seconds} s{:else if run.state === 'failed'}Failed{:else if run.ms !== undefined && run.ms >= 100}{(run.ms / 1000).toFixed(1)} s{/if}
          </span>
          {@render closer()}
        </div>
        <div class="result" bind:this={resultEl}>
          {#if run.state === 'running'}
            <div class="waiting" aria-label="Waiting for the answer">
              <span class="bar" style:width="46%"></span>
              <span class="bar" style:width="96%"></span>
              <span class="bar" style:width="90%"></span>
              <span class="bar" style:width="94%"></span>
              <span class="bar" style:width="58%"></span>
            </div>
          {:else if run.state === 'failed'}
            <p class="failed">{run.text.trim()}</p>
          {:else if !run.text.trim()}
            <p class="quiet">(no output)</p>
          {:else if hasEscapes}
            <pre class="terminal">{#each ansiPieces(run.text) as piece}<span style={piece.style}>{piece.text}</span>{/each}</pre>
          {:else}
            <div class="answer">
              {#each byIndent(run.text) as line}
                {#if line.kind === 'blank'}
                  <div class="blank"></div>
                {:else}
                  <div class={line.kind} style:padding-left={line.indent ? `${line.indent * 0.3}em` : undefined}>
                    {line.text}
                  </div>
                {/if}
              {/each}
            </div>
          {/if}
        </div>
        <div class="hints">
          {#if run.state !== 'running'}<span><kbd>j</kbd><kbd>k</kbd> scroll</span>{/if}
          {#if others.length > 0}
            <span>{#each others as key}<kbd>{key}</kbd>{/each} other look-ups</span>
          {/if}
          <span><kbd>Tab</kbd> back to the text</span>
        </div>
      </div>
    {/if}
  </aside>
</div>

<style>
  /* The card floats over the page, which stays where it is. While the text
     has the focus the card stays up but lets the page be read and clicked. */
  .scrim {
    position: absolute;
    inset: 0;
    z-index: 11;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 48px 32px;
    background: color-mix(in srgb, var(--chrome) 55%, transparent);
    transition: background-color 120ms ease-out;
    animation: fade-in 120ms ease-out;
  }

  .scrim:not(.focused) {
    background: transparent;
    pointer-events: none;
  }

  aside {
    --card: color-mix(in srgb, var(--raised) 75%, var(--page));
    --rule: color-mix(in srgb, var(--text) 7%, var(--card));
    --picked: color-mix(in srgb, var(--text) 8%, var(--card));
    width: min(440px, 100%);
    max-height: 100%;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    border-radius: 14px;
    background: var(--card);
    box-shadow:
      0 0 0 1px var(--line),
      0 30px 80px var(--shadow);
    pointer-events: auto;
    animation: pop-in 140ms ease-out;
  }

  /* With a look-up run the card takes two panes at its full size at once,
     so it does not jump about as the answer arrives. */
  aside.answering {
    width: min(820px, 100%);
    height: min(560px, 100%);
    flex-direction: row;
  }

  @media (prefers-reduced-motion: reduce) {
    .scrim,
    aside,
    .bar {
      animation: none;
      transition: none;
    }
  }

  .label {
    font-family: var(--font-mono);
    font-size: 10px;
    letter-spacing: 0.16em;
    color: var(--muted);
  }

  .label.accent {
    font-size: 10.5px;
    color: var(--accent);
  }

  .close {
    height: 28px;
    display: flex;
    align-items: center;
    padding: 0 2px;
  }

  .intro {
    flex: none;
    padding: 18px 22px 18px 24px;
    border-bottom: 1px solid var(--rule);
  }

  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .query {
    margin-top: 2px;
    font-family: var(--font-reading);
    font-size-adjust: var(--letter-height, none);
    font-style: italic;
    font-size: 36px;
    line-height: 1.15;
    color: var(--heading);
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }

  .query.long {
    font-size: 19px;
    line-height: 1.4;
    -webkit-line-clamp: 4;
    line-clamp: 4;
  }

  .context {
    margin: 10px 0 0;
    font-family: var(--font-reading);
    font-size-adjust: var(--letter-height, none);
    font-style: italic;
    font-size: 14px;
    line-height: 1.55;
    color: var(--muted);
    overflow-wrap: break-word;
  }

  .word {
    font-style: normal;
    color: var(--heading);
    border-bottom: 1px solid var(--accent);
  }

  /* A long list of targets gives way to the answer, and scrolls. */
  .groups {
    flex: 0 1 auto;
    min-height: 0;
    overflow-y: auto;
    scrollbar-width: none;
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 4px 10px 10px;
  }

  .groups.more {
    mask-image: linear-gradient(to bottom, black calc(100% - 32px), transparent);
  }

  .caption {
    padding: 10px 12px 6px;
  }

  .target {
    flex: none;
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
    height: 38px;
    padding: 0 10px 0 12px;
    border-radius: 8px;
    font-size: 14px;
    text-align: left;
    color: var(--text);
  }

  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    text-transform: capitalize;
  }

  .away {
    flex: none;
    color: var(--muted);
  }

  .key {
    flex: none;
    min-width: 20px;
    height: 20px;
    padding: 0 5px;
    display: flex;
    align-items: center;
    justify-content: center;
    border: 1px solid color-mix(in srgb, var(--text) 15%, var(--card));
    border-radius: 5px;
    font-family: var(--font-mono);
    font-size: 10.5px;
    color: var(--accent);
  }

  .target:hover {
    color: var(--heading);
  }

  .target.active {
    background: var(--picked);
    color: var(--heading);
  }

  .target.active .key {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--page);
  }

  aside:not(.focused) .target.active .key {
    border-color: color-mix(in srgb, var(--text) 15%, var(--card));
    background: none;
    color: var(--accent);
  }

  .hints {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 16px;
    padding: 10px 22px 11px 24px;
    border-top: 1px solid var(--rule);
    font-size: 11.5px;
    color: var(--muted);
  }

  .hints span {
    display: flex;
    align-items: center;
    gap: 5px;
  }

  /* ── With an answer: the targets in a rail beside it ── */

  .rail {
    flex: 0 0 228px;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: color-mix(in srgb, var(--page) 45%, var(--card));
    border-right: 1px solid var(--rule);
  }

  .rail .intro {
    padding: 20px 22px 8px;
    border-bottom: none;
  }

  .rail .query {
    margin-top: 6px;
    font-size: 26px;
    line-height: 1.2;
  }

  .rail .query.long {
    font-size: 16px;
    line-height: 1.4;
  }

  .rail .context {
    margin-top: 6px;
    font-size: 12.5px;
    line-height: 1.5;
  }

  .rail .groups {
    flex: 1 1 auto;
    padding-top: 0;
  }

  .rail .target {
    height: 32px;
    font-size: 13.5px;
  }

  .pane {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }

  .pane-top {
    flex: none;
    height: 58px;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 20px 0 34px;
  }

  .status {
    flex: 1;
    text-align: right;
    font-size: 12px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }

  .pane .hints {
    padding: 10px 34px 11px;
  }

  .result {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 6px 34px 24px;
    font-family: var(--font-reading);
    font-size-adjust: var(--letter-height, none);
    font-variant-numeric: var(--reading-figures, oldstyle-nums);
    font-size: 16px;
    line-height: 1.65;
    scrollbar-width: none;
  }

  .result p {
    margin: 0;
  }

  .waiting {
    max-width: 480px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding-top: 8px;
  }

  .bar {
    height: 11px;
    border-radius: 4px;
    background: linear-gradient(
      90deg,
      color-mix(in srgb, var(--text) 9%, var(--card)) 0%,
      color-mix(in srgb, var(--text) 16%, var(--card)) 50%,
      color-mix(in srgb, var(--text) 9%, var(--card)) 100%
    );
    background-size: 200% 100%;
    animation: shimmer 1.6s linear infinite;
  }

  .bar:first-child {
    height: 18px;
  }

  @keyframes shimmer {
    from {
      background-position: 200% 0;
    }
    to {
      background-position: -200% 0;
    }
  }

  .quiet {
    color: var(--muted);
  }

  .failed {
    color: var(--error);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .answer {
    max-width: 62ch;
    color: var(--text);
    text-wrap: pretty;
    overflow-wrap: break-word;
  }

  .head {
    font-size: 1.45em;
    font-weight: 500;
    line-height: 1.3;
    color: var(--heading);
  }

  .entry {
    margin-top: 0.4em;
    font-style: italic;
    color: var(--muted);
  }

  .blank {
    height: 0.62em;
  }

  .terminal {
    margin: 0;
    font-family: var(--font-mono);
    font-size-adjust: none;
    font-size: 12.5px;
    line-height: 1.55;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
