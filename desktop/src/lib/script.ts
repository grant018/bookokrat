import { invoke } from '@tauri-apps/api/core';
import { api, asked } from './api';

/** A place in the window: a point in page pixels, or something found on
    the page. `el` is a selector, narrowed by `text` (the element's text
    contains it) and `nth` (which match, from 0); `words` is a run of the
    book's text. `at` says where in the box found, as fractions of its
    width and height (the middle by default). */
export type Spot =
  | [x: number, y: number]
  | { el: string; text?: string; nth?: number; at?: [number, number] }
  | { words: string; nth?: number; at?: [number, number] }
  /** One of the things a `controls` step listed, by the name and number it gave. */
  | { control: string; nth: number; at?: [number, number] };

/** One step of a replay script (see `BOOKOKRAT_READER_SCRIPT`): press keys,
    click, double-click, drag or right-click at points in the window, type
    into the focused field, pause, write down what is selected, or capture
    the screen. The mouse steps send events the page listens for; they do
    not move the real pointer, so they cannot make the web view's own
    text selection. */
export type ScriptStep =
  | { keys: string; hold?: number }
  | { click: Spot; ctrl?: boolean }
  | { dblclick: Spot }
  | { drag: [x1: number, y1: number, x2: number, y2: number] | Spot; to?: Spot }
  | { menu: Spot }
  /** The same with real mouse input, which the web view's own text
      selection answers to: a drag, or `times` clicks in one place. */
  | { realdrag: [x1: number, y1: number, x2: number, y2: number] | Spot; to?: Spot; hold?: number }
  | { realclick: Spot; times?: number }
  | { realmouse: [kind: 'press' | 'move' | 'hover' | 'release', x: number, y: number] }
  /** Rests the real pointer on a spot, with no button held, for `rest` ms. */
  | { point: Spot; rest?: number }
  /** Turns the wheel over a spot by `by` pixels (down when positive). Only
      the app's own wheel handlers answer; the web view does not scroll. */
  | { wheel: Spot; by: number; ctrl?: boolean }
  /** Selects the first run of these words in the book's text, as a drag
      over them would in a book that is not a PDF. */
  | { pick: string }
  /** The window loses the keyboard, as when another window is clicked. */
  | { blur: true }
  /** Waits until something matching the selector is on the page (or, with
      `gone`, until nothing is), for at most `timeout` ms. */
  | { waitFor: string; gone?: boolean; timeout?: number }
  /** Waits for the page to stop changing and the backend to have answered. */
  | { settle: true }
  /** Records the state of the app and the page under a name, once both
      have come to rest, in `probes.txt` beside the script. */
  | { probe: string }
  /** Lists what can be clicked on the page, in `<name>.txt` beside the script. */
  | { controls: string }
  /** Asks the backend a question that takes no arguments, such as
      `keymap`, and writes the answer to `<into>.txt` beside the script. */
  | { call: string; into: string }
  /** A real click on the middle of the first link that leads to the anchor
      `link`, after resting on it for `hover` ms when given; `hoverOnly`
      rests on it without clicking. `within` (a selector, the page's text by default)
      says where to look, e.g. `.card` for a preview card. */
  | { link: string; hover?: number; hoverOnly?: boolean; within?: string }
  /** Notes where the anchor `check` is now, as pixels below the top of the
      view (or that it is not on the page), in `checks.txt` beside the script. */
  | { check: string }
  | { selection: string }
  /** Files dragged over the window (`files: "enter"` or `"leave"`) or
      dropped on it (`drop`), as the system's drag and drop reports them. */
  | { files: 'enter' | 'leave' }
  | { drop: string[] }
  | { type: string }
  | { wait: number }
  | { shot: string };

const KEY_NAMES: Record<string, string> = {
  Space: ' ',
  Esc: 'Escape',
  Up: 'ArrowUp',
  Down: 'ArrowDown',
  Left: 'ArrowLeft',
  Right: 'ArrowRight',
};

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const painted = () =>
  new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

/** Presses one key written the way bindings are named, e.g. `j`, `C-d`, `S-Tab`. */
async function press(token: string, hold: number) {
  const parts = token.length > 1 ? token.split('-') : [token];
  const name = parts.pop() || '-';
  const key = KEY_NAMES[name] ?? name;
  const init: KeyboardEventInit = {
    key,
    code: key.length === 1 ? `Key${key.toUpperCase()}` : key,
    ctrlKey: parts.includes('C'),
    altKey: parts.includes('A'),
    shiftKey: parts.includes('S'),
    bubbles: true,
    cancelable: true,
  };
  const target = document.activeElement ?? document.body;
  target.dispatchEvent(new KeyboardEvent('keydown', init));
  await sleep(hold);
  target.dispatchEvent(new KeyboardEvent('keyup', init));
}

/** The first run of `words` in the book's text, as a range. */
function rangeOf(words: string, nth = 0): Range | null {
  const root = document.querySelector('main .scroll');
  if (!root) return null;
  if (root.classList.contains('pdf')) {
    root.dispatchEvent(new CustomEvent('script-need-pdf-text'));
  }
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const nodes: { node: Text; start: number }[] = [];
  let text = '';
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    nodes.push({ node: node as Text, start: text.length });
    text += (node as Text).data;
  }
  let from = -1;
  for (let n = 0; n <= nth; n++) {
    from = text.indexOf(words, from + 1);
    if (from < 0) return null;
  }
  const locate = (index: number, end: boolean) => {
    const held = nodes.findLast((entry) => (end ? entry.start < index : entry.start <= index));
    return held ? ([held.node, index - held.start] as const) : null;
  };
  const start = locate(from, false);
  const end = locate(from + words.length, true);
  if (!start || !end) return null;
  const range = document.createRange();
  range.setStart(...start);
  range.setEnd(...end);
  return range;
}

/** Where a spot is in the window, brought into view first if need be. */
async function pointOf(spot: Spot): Promise<[number, number]> {
  if (Array.isArray(spot)) return spot;
  const [fx, fy] = spot.at ?? [0.5, 0.5];
  let box: DOMRect | undefined;
  if ('words' in spot) {
    const range = rangeOf(spot.words, spot.nth);
    range?.startContainer.parentElement?.scrollIntoView({ block: 'center' });
    await painted();
    const boxes = range ? [...range.getClientRects()].filter((b) => b.width > 0) : [];
    // The start of the words is on their first line and the end on their last.
    box = fx > 0.5 ? boxes.at(-1) : boxes[0];
  } else {
    const all =
      'control' in spot
        ? controls()
            .filter((control) => control.el === spot.control && control.nth === spot.nth)
            .map((control) => control.found)
        : [...document.querySelectorAll<HTMLElement>(spot.el)].filter(
            (el) => spot.text === undefined || el.textContent?.includes(spot.text),
          );
    const el = all['control' in spot ? 0 : (spot.nth ?? 0)];
    const seen = el?.getBoundingClientRect();
    if (el && seen && (seen.bottom > innerHeight || seen.top < 0)) {
      el.scrollIntoView({ block: 'center' });
      await painted();
    }
    // Words that run over a line break are in more boxes than one, and
    // the middle of them all may be in none: the first is taken.
    const boxes = el ? [...el.getClientRects()] : [];
    box = boxes.length > 1 && getComputedStyle(el!).display === 'inline' ? boxes[0] : el?.getBoundingClientRect();
  }
  if (!box) throw new Error(`Nothing on the page for ${JSON.stringify(spot)}`);
  return [box.left + box.width * fx, box.top + box.height * fy];
}

/** Sends the events of a mouse press and release to whatever is at a point. */
function mouse(
  names: string[],
  [x, y]: [number, number],
  button: number,
  more: { detail?: number; ctrlKey?: boolean } = {},
) {
  const target = document.elementFromPoint(x, y) ?? document.body;
  for (const name of names) {
    const init = { clientX: x, clientY: y, button, bubbles: true, cancelable: true, ...more };
    const event = name.startsWith('pointer')
      ? new PointerEvent(name, { ...init, pointerId: 1, pointerType: 'mouse', isPrimary: true })
      : new MouseEvent(name, init);
    target.dispatchEvent(event);
    // A real press puts the keyboard in the field it lands on, and takes
    // it from the field it was in.
    if (name === 'mousedown' && button === 0) {
      const field = target.closest<HTMLElement>('input, textarea');
      const had = document.activeElement;
      if (field) field.focus();
      else if (had instanceof HTMLInputElement || had instanceof HTMLTextAreaElement) leave(had);
    }
  }
}

/** Takes the keyboard from a field. A window that does not itself have
    the keyboard, as under test, sends the field no `blur`: it is sent here. */
function leave(field: HTMLElement) {
  let told = false;
  const hear = () => (told = true);
  field.addEventListener('blur', hear, { once: true });
  field.blur();
  field.removeEventListener('blur', hear);
  if (!told) field.dispatchEvent(new FocusEvent('blur'));
}

/** Presses at one point, moves to another in steps, and lets go. */
async function drag([x1, y1, x2, y2]: [number, number, number, number]) {
  mouse(['pointerdown', 'mousedown'], [x1, y1], 0);
  for (let step = 1; step <= 8; step++) {
    const at: [number, number] = [x1 + ((x2 - x1) * step) / 8, y1 + ((y2 - y1) * step) / 8];
    mouse(['pointermove', 'mousemove'], at, 0);
    await sleep(16);
  }
  mouse(['pointerup', 'mouseup'], [x2, y2], 0);
}

/** The two ends of a drag: four numbers, or a spot and where it goes `to`. */
async function ends(
  from: [number, number, number, number] | Spot,
  to: Spot | undefined,
): Promise<[number, number, number, number]> {
  if (Array.isArray(from) && from.length === 4) return from;
  const start = await pointOf(from as Spot);
  return [...start, ...(to ? await pointOf(to) : start)];
}

// ── What a probe records ──────────────────────────────────────

type Call = { cmd: string; error?: string };

/** What went wrong, and what the backend was asked, since the last probe. */
const seen = { errors: [] as string[], calls: [] as Call[], waiting: 0, unanswered: [] as string[] };

/** Notes every error the page raises and every question it puts to the
    backend, for the probes to report. */
function watch() {
  addEventListener('error', (event) => seen.errors.push(`error: ${event.message}`));
  addEventListener('unhandledrejection', (event) => seen.errors.push(`unhandled: ${String(event.reason)}`));
  for (const level of ['error', 'warn'] as const) {
    const said = console[level].bind(console);
    console[level] = (...args: unknown[]) => {
      seen.errors.push(`console.${level}: ${args.map(String).join(' ')}`);
      said(...args);
    };
  }
  asked.listener = (cmd, answer) => {
    if (cmd.startsWith('script_')) return;
    seen.waiting++;
    seen.unanswered.push(cmd);
    answer.then(
      () => seen.calls.push({ cmd }),
      (e) => seen.calls.push({ cmd, error: String(e) }),
    );
    void answer
      .catch(() => {})
      .finally(() => {
        seen.waiting--;
        seen.unanswered.splice(seen.unanswered.indexOf(cmd), 1);
      });
  };
}

function hash(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return (h >>> 0).toString(16);
}

/** A short name for an element: its tag and classes, under its nearest
    named ancestors. */
function nameOf(el: Element): string {
  const parts: string[] = [];
  for (let at: Element | null = el; at && at !== document.body && parts.length < 3; at = at.parentElement) {
    const classes = [...at.classList].filter((c) => !c.startsWith('svelte-') && !c.startsWith('s-'));
    if (at === el || classes.length > 0) parts.unshift([at.tagName.toLowerCase(), ...classes].join('.'));
  }
  return parts.join(' > ');
}

const squeezed = (text: string | null | undefined, most = 80) =>
  [...(text ?? '').split(/\s+/).filter(Boolean).join(' ')].slice(0, most).join('');

/** What the page shows, as far as a check can tell one state from another. */
function pageState() {
  const scrolled: Record<string, [number, number]> = {};
  for (const el of document.querySelectorAll<HTMLElement>('main .scroll, .overlay *, aside *, nav *')) {
    if (el.clientHeight === 0) continue;
    if (el.scrollHeight <= el.clientHeight + 1 && el.scrollWidth <= el.clientWidth + 1) continue;
    if (el.closest('.prose, .scroll .pages')) continue;
    if (!/auto|scroll|hidden/.test(getComputedStyle(el).overflow)) continue;
    scrolled[nameOf(el)] = [Math.round(el.scrollTop), Math.round(el.scrollLeft)];
  }
  const marked: Record<string, string[]> = {};
  for (const [name, highlight] of CSS.highlights) {
    marked[name] = [...highlight].slice(0, 40).map((range) => squeezed(range.toString(), 40));
  }
  const caret = document.querySelector<HTMLElement>('.vim-cursor');
  const field = document.activeElement;
  const lines = (selector: string) =>
    [...document.querySelectorAll<HTMLElement>(selector)].map((el) => `${nameOf(el)}: ${squeezed(el.textContent)}`);
  // A cursor is told by where it is in its list as well as by what it is on.
  const rows = (selector: string) =>
    [...document.querySelectorAll<HTMLElement>(selector)].map((el) => {
      const index = el.parentElement ? [...el.parentElement.children].indexOf(el) : 0;
      return `${nameOf(el)} #${index}: ${squeezed(el.textContent)}`;
    });
  return {
    html: hash(document.body.innerHTML),
    look: hash(document.documentElement.style.cssText + document.documentElement.className),
    scrolled,
    cursors: rows('.cursor, [aria-selected="true"], [aria-current="true"]'),
    current: rows('.current, .active'),
    rows: {
      contents: document.querySelectorAll('nav .row').length,
      panel: document.querySelectorAll('aside .row, aside .target').length,
      screen: document.querySelectorAll('.overlay .row, .overlay .book').length,
    },
    focused: lines('.focused'),
    pressed: lines('[aria-pressed="true"], [aria-checked="true"]'),
    field:
      field && field !== document.body
        ? `${nameOf(field)}${field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement ? `=${field.value}` : ''}`
        : null,
    selection: squeezed(getSelection()?.toString(), 200),
    caret: caret?.isConnected && caret.offsetParent ? `${caret.style.left} ${caret.style.top} ${caret.style.width}` : null,
    visual: document.querySelectorAll('.vim-marks > *').length,
    picked: document.querySelectorAll('.pdf .picked').length,
    marked,
    status: lines('footer'),
    screens: lines('.overlay > section, .overlay > div, .sheet, .card, .drop').map((line) => line.split(':')[0]!),
    picture: document.querySelector<HTMLElement>('.frame img')?.style.cssText ?? null,
  };
}

/** Waits for the page to stop changing and the backend to have answered. */
async function rest(): Promise<number> {
  const start = performance.now();
  let last = '';
  let still = 0;
  while (performance.now() - start < 3000) {
    await painted();
    await sleep(50);
    const page = pageState();
    const now = `${seen.waiting} ${page.html} ${JSON.stringify(page.scrolled)}`;
    still = now === last && seen.waiting === 0 ? still + 1 : 0;
    if (still >= 3) break;
    last = now;
  }
  return Math.round(performance.now() - start);
}

type Control = { el: string; nth: number; label: string; off: boolean; found: HTMLElement };

/** Classes that come and go with the cursor and the focus, and so do not
    say what an element is. */
const PASSING = ['cursor', 'current', 'focused', 'active', 'open', 'here', 'shown'];

/** Everything on the page made to be clicked, each with a spot to find it by. */
function controls(): Control[] {
  const counts = new Map<string, number>();
  const out: Control[] = [];
  const all = document.querySelectorAll<HTMLElement>(
    'button, a[href], a[data-target], main img, input, textarea, [role="tab"], [role="switch"], [role="menuitem"], [role="button"], [tabindex]',
  );
  // A menu, a picture or a screen opened over the rest is all there is to click.
  const over = [...document.querySelectorAll('.overlay, .frame, .menu')].at(-1);
  for (const el of all) {
    if (over && !over.contains(el)) continue;
    const plain = (c: string) => /^[a-z][a-z-]*$/.test(c) && !PASSING.includes(c);
    const classes = [...el.classList].filter(plain);
    const home = el.closest('.menu, .overlay > *, .sheet, aside, nav, main');
    const homeClass = home ? [...home.classList].find(plain) : undefined;
    const homeLabel = home?.getAttribute('aria-label');
    const homeName = !home
      ? ''
      : `${home.tagName.toLowerCase()}${homeClass ? `.${homeClass}` : homeLabel ? `[aria-label="${homeLabel}"]` : ''} `;
    const selector = `${homeName}${el.tagName.toLowerCase()}${classes.map((c) => `.${c}`).join('')}`;
    const nth = counts.get(selector) ?? 0;
    counts.set(selector, nth + 1);
    // Not what is hidden, or lies under a screen opened over it.
    const box = el.getBoundingClientRect();
    const top = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    const inView = box.bottom > 0 && box.top < innerHeight;
    if (!el.offsetParent || (inView && top && !el.contains(top) && !top.contains(el))) continue;
    out.push({
      el: selector,
      nth,
      label: squeezed(el.getAttribute('aria-label') ?? el.textContent ?? '', 60),
      off: el instanceof HTMLButtonElement && el.disabled,
      found: el,
    });
  }
  return out;
}

/** Plays the steps. `app` tells what the app itself knows of its state,
    for the probes to record beside what the page shows. */
export async function runScript(steps: ScriptStep[], app: () => unknown) {
  const checks: string[] = [];
  const probes: unknown[] = [];
  watch();
  try {
    for (const step of steps) {
      try {
        await play(step, checks, probes, app);
      } catch (e) {
        // A step that cannot be played is itself a finding; the rest still run.
        seen.errors.push(`step ${JSON.stringify(step)}: ${String(e)}`);
      }
    }
    if (seen.errors.length > 0) await api.scriptNote('errors', seen.errors.join('\n'));
  } finally {
    await api.quit();
  }
}

async function play(step: ScriptStep, checks: string[], probes: unknown[], app: () => unknown) {
  if ('keys' in step) {
    for (const token of step.keys.split(' ').filter(Boolean)) {
      await press(token, step.hold ?? 30);
      await sleep(40);
    }
  } else if ('click' in step) {
    const names = ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click'];
    mouse(names, await pointOf(step.click), 0, { detail: 1, ctrlKey: step.ctrl });
  } else if ('dblclick' in step) {
    const at = await pointOf(step.dblclick);
    const names = ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click'];
    mouse(names, at, 0, { detail: 1 });
    mouse([...names, 'dblclick'], at, 0, { detail: 2 });
  } else if ('drag' in step) {
    await drag(await ends(step.drag, step.to));
  } else if ('realdrag' in step) {
    const [x1, y1, x2, y2] = await ends(step.realdrag, step.to);
    await api.scriptMouse('press', x1, y1);
    for (let n = 1; n <= 10; n++) {
      await sleep(20);
      await api.scriptMouse('move', x1 + ((x2 - x1) * n) / 10, y1 + ((y2 - y1) * n) / 10);
    }
    await sleep(step.hold ?? 20);
    await api.scriptMouse('release', x2, y2);
    await sleep(60);
  } else if ('realclick' in step) {
    const at = await pointOf(step.realclick);
    for (let n = 0; n < (step.times ?? 1); n++) {
      await api.scriptMouse('press', ...at);
      await sleep(20);
      await api.scriptMouse('release', ...at);
      await sleep(60);
    }
  } else if ('point' in step) {
    const at = await pointOf(step.point);
    await api.scriptMouse('hover', at[0] - 2, at[1]);
    await api.scriptMouse('hover', ...at);
    await sleep(step.rest ?? 600);
  } else if ('wheel' in step) {
    const [x, y] = await pointOf(step.wheel);
    const target = document.elementFromPoint(x, y) ?? document.body;
    const init = { clientX: x, clientY: y, deltaY: step.by, ctrlKey: step.ctrl, bubbles: true, cancelable: true };
    target.dispatchEvent(new WheelEvent('wheel', init));
  } else if ('pick' in step) {
    const range = rangeOf(step.pick);
    if (!range) throw new Error(`“${step.pick}” is not in the text on the page`);
    range.startContainer.parentElement?.scrollIntoView({ block: 'center' });
    const selection = getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);
  } else if ('blur' in step) {
    dispatchEvent(new Event('blur'));
  } else if ('waitFor' in step) {
    const until = performance.now() + (step.timeout ?? 3000);
    while (Boolean(document.querySelector(step.waitFor)) === Boolean(step.gone)) {
      if (performance.now() > until) {
        throw new Error(`${step.waitFor} ${step.gone ? 'was still there' : 'never came'}`);
      }
      await sleep(30);
    }
  } else if ('settle' in step) {
    await rest();
  } else if ('probe' in step) {
    const rested = await rest();
    probes.push({
      name: step.probe,
      rested,
      app: app(),
      page: pageState(),
      errors: seen.errors.splice(0),
      calls: seen.calls.splice(0),
      unanswered: [...seen.unanswered],
    });
    await api.scriptNote('probes', JSON.stringify(probes));
  } else if ('controls' in step) {
    await rest();
    await api.scriptNote(step.controls, JSON.stringify(controls().map(({ found: _, ...rest }) => rest)));
  } else if ('call' in step) {
    await api.scriptNote(step.into, JSON.stringify(await invoke(step.call)));
  } else if ('link' in step) {
    const scope = step.within ?? '.scroll .prose';
    const link = [...document.querySelectorAll<HTMLElement>(`${scope} a[data-target]`)].find(
      (a) => a.dataset.target === step.link,
    );
    if (!step.within) {
      link?.scrollIntoView({ block: 'center' });
      await painted();
    }
    const box = link?.getClientRects()[0];
    if (!box) throw new Error(`No link to ${step.link} on the page`);
    const at: [number, number] = [box.left + box.width / 2, box.top + box.height / 2];
    if (step.hover !== undefined) {
      await api.scriptMouse('hover', at[0] - 2, at[1]);
      await api.scriptMouse('hover', ...at);
      await sleep(step.hover);
    }
    if (step.hoverOnly) return;
    await api.scriptMouse('press', ...at);
    await sleep(20);
    await api.scriptMouse('release', ...at);
    await sleep(60);
  } else if ('check' in step) {
    const el = document.querySelector(`.prose [data-anchor="${CSS.escape(step.check)}"]`);
    const view = document.querySelector('.scroll')?.getBoundingClientRect();
    const top = el && view ? Math.round(el.getBoundingClientRect().top - view.top) : null;
    checks.push(`${step.check}\t${top === null ? 'not on the page' : top}`);
    await api.scriptNote('checks', checks.join('\n'));
  } else if ('realmouse' in step) {
    await api.scriptMouse(...step.realmouse);
  } else if ('selection' in step) {
    // With how far the text has scrolled, to tell a selection that
    // grew by scrolling from one that grew in place.
    const scrolled = document.querySelector('.scroll')?.scrollTop ?? 0;
    const text = getSelection()?.toString() ?? '';
    await api.scriptNote(step.selection, `${text}\n[scrolled ${Math.round(scrolled)}]`);
  } else if ('files' in step || 'drop' in step) {
    const detail = 'drop' in step ? { kind: 'drop', paths: step.drop } : { kind: step.files, paths: [] };
    dispatchEvent(new CustomEvent('script-files', { detail }));
  } else if ('menu' in step) {
    mouse(['contextmenu'], await pointOf(step.menu), 2);
  } else if ('type' in step) {
    const field = document.activeElement;
    if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) {
      field.value += step.type;
      field.dispatchEvent(new Event('input', { bubbles: true }));
    }
  } else if ('wait' in step) {
    await sleep(step.wait);
  } else {
    await document.fonts.ready;
    await painted();
    await api.scriptShot(step.shot);
  }
}
