// The cases of the action tests: every place in the reader a person can
// act from (a "surface"), every key bound there, everything there is to
// click, and a set of longer flows written by hand.
//
// A case is `{ id, surface, title, act, check?, pre?, inert?, exits?, files? }`.
// `act` is a list of replay steps (see desktop/src/lib/script.ts). The
// state of the app is recorded before and after them; `check(before,
// after, extra)` returns null when the action did what it should, or a
// sentence saying what was wrong. A case with no `check` is only watched:
// the report says what changed, and flags it when nothing did.

import { TEXT } from './fixture.mjs';

// ── Reading a recorded state ───────────────────────────────────

/** The value at a dotted path, e.g. `app.prefs.justify`. */
export const at = (state, path) => path.split('.').reduce((value, key) => value?.[key], state);

const say = (problem, fine) => (fine ? null : problem);
const shown = (value) => (typeof value === 'string' ? value : JSON.stringify(value));

/** Every check must pass; the first complaint is the answer. */
const all =
  (...checks) =>
  (b, a, x) =>
    checks.map((check) => check(b, a, x)).find(Boolean) ?? null;

const becomes = (path, value) => (b, a) =>
  say(`${path} should become ${shown(value)}, and is ${shown(at(a, path))}`, shown(at(a, path)) === shown(value));
const changes = (path) => (b, a) =>
  say(`${path} should change, and stayed ${shown(at(a, path))}`, shown(at(a, path)) !== shown(at(b, path)));
const stays = (path) => (b, a) =>
  say(`${path} should stay ${shown(at(b, path))}, and became ${shown(at(a, path))}`, shown(at(a, path)) === shown(at(b, path)));
const flips = (path) => (b, a) =>
  say(`${path} should flip from ${at(b, path)}, and is ${at(a, path)}`, at(a, path) === !at(b, path));
const steps = (path, by) => (b, a) =>
  say(
    `${path} should go from ${at(b, path)} to ${at(b, path) + by}, and is ${at(a, path)}`,
    Math.abs(at(a, path) - (at(b, path) + by)) < 1e-6,
  );
const grows = (path) => (b, a) =>
  say(`${path} should grow from ${at(b, path)}, and is ${at(a, path)}`, at(a, path) > at(b, path));
const shrinks = (path) => (b, a) =>
  say(`${path} should shrink from ${at(b, path)}, and is ${at(a, path)}`, at(a, path) < at(b, path));
const says = (pattern) => (b, a) =>
  say(
    `a message matching ${pattern} should be shown; shown: ${shown(a.app.flashed.map((m) => m.text))}`,
    a.app.flashed.some((m) => pattern.test(m.text)),
  );
const quiet = (b, a) =>
  say(`no error should be shown; shown: ${shown(a.app.flashed.filter((m) => m.error).map((m) => m.text))}`, !a.app.flashed.some((m) => m.error));

/** How far down the text on screen is: the chapter (or page), then the scroll. */
const depth = (state) => (state.app.current ?? 0) * 1e7 + (state.app.place?.scrollTop ?? 0);
const down = (b, a) => say(`the text should move down (from ${depth(b)} to ${depth(a)})`, depth(a) > depth(b));
const up = (b, a) => say(`the text should move up (from ${depth(b)} to ${depth(a)})`, depth(a) < depth(b));

/** The cursor of a list: `#<row> <text>` of the first cursor under `where`. */
const cursorIn = (state, where) => {
  const under = state.page.cursors.filter((text) => text.includes(where));
  const line = under.find((text) => text.split(' #')[0].includes('.cursor')) ?? under[0];
  const found = line?.match(/#(\d+): (.*)$/);
  return found ? { row: Number(found[1]), text: found[2] } : null;
};
const cursorMoves = (where, direction) => (b, a) => {
  const [from, to] = [cursorIn(b, where), cursorIn(a, where)];
  if (!from || !to) return `there should be a cursor in ${where}`;
  return say(
    `the cursor in ${where} should move ${direction > 0 ? 'on' : 'back'} from row ${from.row}, and is on row ${to.row}`,
    direction > 0 ? to.row > from.row : to.row < from.row,
  );
};
const cursorChanges = (where) => (b, a) =>
  say(`the cursor in ${where} should move, and stayed on ${shown(cursorIn(a, where))}`, shown(cursorIn(a, where)) !== shown(cursorIn(b, where)));

/** The scroll position of the first scrolling box whose name has `where`. */
const scrollOf = (state, where) => Object.entries(state.page.scrolled).find(([name]) => name.includes(where))?.[1]?.[0] ?? 0;
const scrolls = (where, direction) => (b, a) =>
  say(
    `${where} should scroll ${direction > 0 ? 'down' : 'up'} (from ${scrollOf(b, where)} to ${scrollOf(a, where)})`,
    direction > 0 ? scrollOf(a, where) > scrollOf(b, where) : scrollOf(a, where) < scrollOf(b, where),
  );

const copied = (pattern) => (b, a, x) =>
  say(`the clipboard should match ${pattern}; it has ${shown((x.clipboard ?? '(nothing)').slice(0, 80))}`, pattern.test(x.clipboard ?? ''));
const opened = (pattern) => (b, a, x) =>
  say(`${pattern} should have been opened outside the reader; opened: ${shown(x.opened ?? '(nothing)')}`, pattern.test(x.opened ?? ''));

// ── Surfaces ───────────────────────────────────────────────────

const key = (keys) => ({ keys });
const settle = { settle: true };

/** The made book, in its second chapter, half a screen down: every
    direction has somewhere to go. */
const EPUB = [{ waitFor: '.prose .run' }, settle, key('l'), settle, key('C-d'), settle];
/** The made book at its start, where the links, the note and the picture are. */
const EPUB_TOP = [{ waitFor: '.prose .run' }, settle];
/** The PDF on its third page. */
const PDF = [{ waitFor: '.pdf .page' }, settle, key('l'), settle, key('l'), settle];
/** From there to the ninth page by its number. */
const FAR_PAGE = [key('Space g'), { type: '9' }, key('Enter'), settle];
const PDF_TOP = [{ waitFor: '.pdf .page' }, settle];
/** The made book with a highlight, a note and a bookmark in its first chapter. */
const ANNOTATED = [
  ...EPUB_TOP,
  { pick: TEXT.phrase },
  key('H'),
  { waitFor: '.menu' },
  key('y'),
  settle,
  { pick: TEXT.other },
  key('a'),
  { waitFor: 'aside textarea' },
  { type: 'A note on the bell' },
  key('C-Enter'),
  settle,
  key('m a'),
  settle,
];
/** From the library, with every book on the shelf: the made book opened
    there, in its second chapter, half a screen down. A reader started
    with one book has only that book on its shelf. */
const FROM_SHELF = [
  { waitFor: '.library .book' },
  settle,
  { click: { el: '.library .book[data-book*="companion"]' } },
  { waitFor: '.prose .run' },
  settle,
  key('l'),
  settle,
  key('C-d'),
  settle,
];
/** Two books read, the made one last. */
const WELL_READ = [
  { waitFor: '.library .book' },
  settle,
  { click: { el: '.library .book[data-book*="digital_frontier"]' } },
  { waitFor: '.prose .run' },
  settle,
  key('Tab b'),
  { waitFor: '.library .book' },
  { click: { el: '.library .book[data-book*="companion"]' } },
  { waitFor: '.prose .run' },
  settle,
];

/** Where a person can be when they act. `open` is what the reader is
    started with; `steps` lead from there to the surface; `contexts` are
    the keymap contexts whose bindings apply, nearest first. `kind` groups
    surfaces that answer alike. */
export const SURFACES = {
  library: {
    about: 'The library, with no book open',
    open: 'library',
    kind: 'library',
    steps: [{ waitFor: '.library .book' }, settle],
    contexts: ['nav'],
  },
  'library.book': {
    about: 'The library, come to from an open book',
    open: 'library',
    kind: 'library',
    book: true,
    steps: [...FROM_SHELF, key('Tab b'), { waitFor: '.library .book' }, settle],
    contexts: ['nav'],
  },
  epub: { about: 'A book, reading', open: 'epub', kind: 'reader', book: true, steps: EPUB, contexts: ['content'] },
  'epub.contents': {
    about: 'A book, with the keyboard in the contents list',
    open: 'epub',
    kind: 'contents',
    book: true,
    steps: [...EPUB, key('Tab'), settle],
    contexts: ['nav'],
  },
  'epub.normal': {
    about: 'A book, with the cursor shown (normal mode)',
    open: 'epub',
    kind: 'normal',
    book: true,
    steps: [...EPUB, key('n'), settle, key('j j w w'), settle],
    contexts: ['epub_normal', 'content'],
  },
  'epub.visual': {
    about: 'A book, with text selected by the cursor (visual mode)',
    open: 'epub',
    kind: 'visual',
    book: true,
    selection: true,
    steps: [...EPUB, key('n'), settle, key('j j w w v w w'), settle],
    contexts: ['epub_normal', 'content'],
  },
  pdf: { about: 'A PDF, reading', open: 'pdf', kind: 'reader', book: true, paged: true, steps: PDF, contexts: ['pdf', 'content'] },
  'pdf.contents': {
    about: 'A PDF, with the keyboard in the contents list',
    open: 'pdf',
    kind: 'contents',
    book: true,
    paged: true,
    steps: [...PDF, key('Tab'), settle],
    contexts: ['nav'],
  },
  'pdf.normal': {
    about: 'A PDF, with the cursor shown (normal mode)',
    open: 'pdf',
    kind: 'normal',
    book: true,
    paged: true,
    steps: [...PDF, key('n'), settle, key('j j w w'), settle],
    contexts: ['pdf_normal', 'pdf', 'content'],
  },
  help: {
    about: 'The keyboard shortcuts screen',
    open: 'epub',
    kind: 'screen',
    book: true,
    steps: [...EPUB, key('?'), { waitFor: '.help' }, settle],
    contexts: ['popup.help'],
  },
  history: {
    about: 'The reading history screen',
    open: 'library',
    kind: 'screen',
    book: true,
    steps: [...WELL_READ, { wait: 700 }, key('Space h'), { waitFor: '.history .row' }, settle],
    contexts: ['popup.history'],
  },
  stats: {
    about: 'The book statistics screen',
    open: 'epub',
    kind: 'screen',
    book: true,
    steps: [...EPUB, key('Space d'), { waitFor: '.stats .row' }, settle],
    contexts: ['popup.stats'],
  },
  appearance: {
    about: 'The appearance screen',
    open: 'epub',
    kind: 'screen',
    book: true,
    steps: [...EPUB, key('Space t'), { waitFor: '.appearance' }, settle],
    contexts: ['popup.settings'],
  },
  notes: {
    about: 'The notes and bookmarks panel',
    open: 'epub',
    kind: 'panel',
    book: true,
    steps: [...ANNOTATED, key('Space a'), { waitFor: 'aside .row' }, settle],
    contexts: ['popup.comments'],
  },
  search: {
    about: 'The search panel, with results',
    open: 'epub',
    kind: 'panel',
    book: true,
    steps: [...EPUB, key('Space F'), { waitFor: 'aside input' }, { type: TEXT.rare }, key('Enter'), { waitFor: 'aside .row' }, settle],
    contexts: ['popup.search'],
  },
  lookup: {
    about: 'The look-up panel',
    open: 'epub',
    kind: 'panel',
    book: true,
    steps: [...EPUB_TOP, { pick: TEXT.phrase }, key('Space l'), { waitFor: 'aside .target' }, settle],
    contexts: [],
  },
};

/** States that only the mouse surveys start from: menus, and screens
    with nothing bound of their own. */
const MOUSE_ONLY = {
  'library.empty': { about: 'The library with nothing in it', open: null, steps: [{ waitFor: '.library' }, settle] },
  'epub.top': { about: 'A book at its start, with links and a picture', open: 'epub', steps: EPUB_TOP },
  'epub.annotated': { about: 'A book with a highlight, a note and a bookmark', open: 'epub', steps: ANNOTATED },
  'pdf.top': { about: 'A PDF on its first page', open: 'pdf', steps: PDF_TOP },
  'pdf.links': { about: 'A PDF with links', open: 'links', steps: PDF_TOP },
  'menu.text': {
    about: 'The menu of a word in a book',
    open: 'epub',
    steps: [...EPUB_TOP, { menu: { words: 'C1P01' } }, { waitFor: '.menu' }, settle],
  },
  'menu.highlight': {
    about: 'The menu of a highlighted passage',
    open: 'epub',
    steps: [...ANNOTATED, { menu: { words: TEXT.phrase } }, { waitFor: '.menu' }, settle],
  },
  'menu.note': {
    about: 'The menu of a passage with a note',
    open: 'epub',
    steps: [...ANNOTATED, { menu: { words: TEXT.other } }, { waitFor: '.menu' }, settle],
  },
  'menu.margin': {
    about: 'The menu of the reader away from the text',
    open: 'epub',
    steps: [...EPUB, { menu: { el: 'nav' } }, { waitFor: '.menu' }, settle],
  },
  'menu.palette': {
    about: 'The highlight colours, opened with H on a selection',
    open: 'epub',
    steps: [...EPUB_TOP, { pick: TEXT.phrase }, key('H'), { waitFor: '.menu' }, settle],
  },
  'menu.pdf': {
    about: 'The menu of a word in a PDF',
    open: 'pdf',
    steps: [...PDF_TOP, { menu: { words: 'Comprehensive' } }, { waitFor: '.menu' }, settle],
  },
  'menu.library.book': {
    about: 'The menu of a book in the library',
    open: 'library',
    steps: [...SURFACES['library.book'].steps, { menu: { el: '.library .book[data-book*="digital_frontier"]' } }, { waitFor: '.menu' }, settle],
  },
  'menu.library': {
    about: 'The menu of the library away from the books',
    open: 'library',
    steps: [...SURFACES['library.book'].steps, { menu: { el: '.library header' } }, { waitFor: '.menu' }, settle],
  },
  'menu.add': {
    about: 'The ways to add books, opened in the library',
    open: 'library',
    steps: [...SURFACES.library.steps, key('a'), { waitFor: '.menu' }, settle],
  },
  'menu.help': { about: 'The menu of the shortcuts screen', open: 'epub', steps: [...SURFACES.help.steps, { menu: { el: '.help' } }, { waitFor: '.menu' }, settle] },
  'menu.appearance': {
    about: 'The menu of the appearance screen',
    open: 'epub',
    steps: [...SURFACES.appearance.steps, { menu: { el: '.appearance .preview' } }, { waitFor: '.menu' }, settle],
  },
  'notes.writing': {
    about: 'The notes panel, with a note being written',
    open: 'epub',
    steps: [...EPUB_TOP, { pick: TEXT.other }, key('a'), { waitFor: 'aside textarea' }, { type: 'Half a note' }, settle],
  },
  'lookup.answer': {
    about: 'The look-up panel, showing an answer',
    open: 'epub',
    steps: [...SURFACES.lookup.steps, key('Enter'), settle],
  },
  'launch.missing': { about: 'Started with a file that is not there', open: (world) => `${world.odd}/nowhere.epub`, steps: [{ waitFor: '.library' }, settle] },
  'launch.broken': { about: 'Started with a file that is not a book inside', open: (world) => `${world.odd}/broken.epub`, steps: [{ waitFor: '.library, .prose' }, settle] },
  'launch.html': { about: 'Started with a web page', open: (world) => `${world.odd}/page.html`, steps: [{ waitFor: '.prose .run' }, settle] },
  image: {
    about: 'A picture opened from the text',
    open: 'epub',
    steps: [...EPUB_TOP, { click: { el: '.prose img' } }, { waitFor: '.frame' }, settle],
  },
};

export const ALL_SURFACES = { ...SURFACES, ...MOUSE_ONLY };

// ── What each command should do ────────────────────────────────

/** Commands of the terminal app that have no meaning in a window. */
const TERMINAL_ONLY = {
  force_redraw: 'redraws the terminal; a window redraws itself',
  suspend: 'suspends the terminal app to the shell',
  toggle_profiling: "the terminal app's profiler",
  dump_debug_state: "the terminal app's debug dump",
  nop: 'bound to nothing on purpose',
};

const SCREEN_OF = {
  toggle_help: 'help',
  toggle_reading_history: 'history',
  toggle_book_stats: 'stats',
  open_settings: 'appearance',
  open_theme_selector: 'appearance',
};

/** Where the cursor of each screen's list is, as a probe names it. */
const LIST = {
  library: 'button.book',
  contents: 'div.row',
  help: 'help',
  history: '.history',
  stats: '.stats',
  appearance: '.appearance',
  notes: 'aside',
  search: 'aside',
};

/** What `action` should do on `surface`: `{ check }`, with `pre` for steps
    to make first, `inert` with the reason when it rightly does nothing,
    `exits` when the reader should close. Undefined when the tests have
    no opinion: the case is then only watched. */
export function expectation(name, surface, action) {
  const { kind, paged, book } = surface;
  const reading = kind === 'reader' || kind === 'normal' || kind === 'visual';
  const inBook = reading || kind === 'contents' || kind === 'panel';
  const cursor = kind === 'normal' || kind === 'visual';

  if (TERMINAL_ONLY[action]) return { inert: TERMINAL_ONLY[action] };

  // The screens that open over everything, and close with the same key.
  if (SCREEN_OF[action]) {
    const screen = SCREEN_OF[action];
    // Whether one screen should open over another is not for the tests to say.
    if (kind === 'screen' && name !== screen && screen !== 'help') return undefined;
    if (!book && screen === 'stats') return { inert: 'no book is open to have statistics' };
    // Whether the book behind the library should answer is not for the tests to say.
    if (kind === 'library' && screen === 'stats') return undefined;
    if (name === screen) return { check: all(changes('app.view'), (b, a) => say('the screen should close', a.app.view !== screen)) };
    return { check: becomes('app.view', screen) };
  }
  if (action === 'quit') return { exits: true };
  if (kind !== 'screen') {
    if (action === 'reload_keybindings') return { check: says(/Keybindings reloaded/) };
    if (action === 'toggle_zen_border') return { check: flips('app.prefs.zen_border') };
  }

  if (kind === 'library') {
    const here = LIST.library;
    switch (action) {
      case 'move_down':
      case 'move_right':
      case 'expand':
      case 'scroll_half_down':
      case 'scroll_page_down':
      case 'go_bottom':
        return { check: all(cursorMoves(here, 1), changes('app.shelf')) };
      case 'move_up':
      case 'move_left':
      case 'collapse':
      case 'scroll_half_up':
      case 'scroll_page_up':
      case 'go_top':
        return { pre: [key('G'), settle], check: all(cursorMoves(here, -1), changes('app.shelf')) };
      case 'select':
        return { check: all(becomes('app.view', 'reader'), (b, a) => say('the book under the cursor should open', a.app.book === b.app.shelf)) };
      case 'start_search':
        return { check: becomes('app.prompt.kind', 'books') };
      case 'next_search_match':
      case 'prev_search_match':
        return { pre: [key('/'), { type: 'the' }, key('Enter'), settle], check: cursorChanges(here) };
      case 'toggle_sort_order':
        return { check: all(changes('app.prefs.library_sort'), says(/Library ordered/)) };
      case 'add_to_library':
        return { check: (b, a) => say('a menu with “Add a folder…” should open', Boolean(a.app.menu?.some((label) => label.startsWith('Add a folder')))) };
      case 'delete_entry':
        return { check: all((b, a) => say('one book should leave the shelf', a.app.books.length === b.app.books.length - 1), says(/Removed/)) };
      case 'switch_nav_mode':
      case 'cancel':
        return book ? { check: becomes('app.view', 'reader') } : { inert: 'there is no book to go back to' };
      case 'switch_focus':
        return undefined;
      default:
        return book ? undefined : { inert: 'no book is open' };
    }
  }

  // Commands that mean the same wherever a book is open.
  if (inBook || kind === 'screen') {
    const main = kind !== 'screen';
    switch (action) {
      case 'toggle_zen_mode':
        return main ? { check: flips('app.zen') } : undefined;
      case 'toggle_comments_viewer':
        if (!main) return undefined;
        return name === 'notes'
          ? { check: becomes('app.notes', null) }
          : { check: (b, a) => say('the notes panel should open', a.app.notes !== null && a.app.focus === 'notes') };
      case 'open_book_search':
      case 'open_book_search_fresh':
        return main ? { check: all(becomes('app.search', true), becomes('app.focus', 'search')) } : undefined;
      case 'open_external_viewer':
        return main ? { check: all(opened(new RegExp(paged ? 'test_comprehensive' : 'companion')), says(/Opened/)) } : undefined;
      case 'copy_chapter_text':
        return main ? { check: all(copied(paged ? /\w{4,}/ : /C\dP\d\d/), says(/Copied \d+ characters/)) } : undefined;
      case 'copy_toc_item':
        if (!main) return undefined;
        if (!paged) return { check: copied(/C\dP\d\d/) };
        return kind === 'contents' ? { check: copied(/\w/) } : undefined;
      case 'toggle_justify_text':
        if (!main) return undefined;
        return paged ? { inert: 'a PDF has its lines set already' } : { check: flips('app.prefs.justify') };
      case 'toggle_pdf_watching':
        return main && paged ? { check: flips('app.pdf.watching') } : undefined;
      case 'toggle_pdf_page_layout':
        return main && paged ? { check: flips('app.prefs.pdf_spread') } : undefined;
      case 'toggle_pdf_render_mode':
        return main && paged ? { check: flips('app.prefs.pdf_paged') } : undefined;
      case 'go_to_page':
        return main && paged ? { check: becomes('app.prompt.kind', 'page') } : undefined;
      case 'lookup_selection':
        if (!main) return undefined;
        return surface.selection
          ? { check: (b, a) => say('the look-up panel should open on the selection', Boolean(a.app.lookup) && a.app.focus === 'lookup') }
          : name === 'lookup'
            ? undefined
            : { check: says(/select/i) };
      case 'shrink_nav_panel':
        return main ? { check: steps('app.prefs.nav_width', -20) } : undefined;
      case 'expand_nav_panel':
        return main ? { check: steps('app.prefs.nav_width', 20) } : undefined;
      case 'reset_nav_panel_width':
        return main ? { pre: [key('> >'), settle], check: becomes('app.prefs.nav_width', 280) } : undefined;
      default:
        break;
    }
  }

  if (kind === 'contents') {
    const here = 'nav';
    switch (action) {
      case 'move_down':
      case 'scroll_half_down':
      case 'scroll_page_down':
      case 'go_bottom':
        return { check: cursorMoves(here, 1) };
      case 'move_up':
      case 'scroll_half_up':
      case 'scroll_page_up':
      case 'go_top':
        return { pre: [key('G'), settle], check: cursorMoves(here, -1) };
      case 'select':
        return { pre: [key('G'), settle], check: changes('app.current') };
      case 'switch_focus':
        return { check: becomes('app.focus', 'content') };
      case 'switch_nav_mode':
        return { check: becomes('app.view', 'library') };
      case 'start_search':
        return { check: becomes('app.prompt.kind', 'contents') };
      case 'next_search_match':
      case 'prev_search_match':
        return { pre: [key('/'), { type: 'the' }, key('Enter'), settle], check: cursorChanges(here) };
      case 'collapse':
      case 'collapse_all':
        return paged ? undefined : { check: shrinks('page.rows.contents') };
      case 'expand':
        return paged ? undefined : { pre: [key('h'), settle], check: grows('page.rows.contents') };
      case 'expand_all':
        return paged ? undefined : { pre: [key('H'), settle], check: grows('page.rows.contents') };
      default:
        return undefined;
    }
  }

  if (reading) {
    switch (action) {
      case 'scroll_down':
      case 'scroll_half_down':
      case 'scroll_page_down':
      case 'go_bottom':
        return { check: down };
      case 'scroll_up':
      case 'scroll_half_up':
      case 'scroll_page_up':
      case 'go_top':
        return { check: up };
      // The cursor is put at the end of its line first for a move back
      // along it, and at the start for a move on.
      case 'move_right':
      case 'word_forward':
      case 'big_word_forward':
      case 'word_end':
      case 'big_word_end':
      case 'line_end':
      case 'line_middle':
        return cursor ? { pre: [key('0'), settle], check: changes('page.caret') } : undefined;
      case 'move_left':
      case 'word_backward':
      case 'big_word_backward':
      case 'line_start':
      case 'first_non_blank':
        return cursor ? { pre: [key('$'), settle], check: changes('page.caret') } : undefined;
      case 'move_down':
      case 'move_up':
        return cursor ? { check: changes('page.caret') } : undefined;
      case 'paragraph_forward':
        return cursor ? { check: changes('page.caret') } : paged ? undefined : { check: down };
      case 'paragraph_backward':
        return cursor ? { check: changes('page.caret') } : paged ? undefined : { check: up };
      case 'next_chapter':
      case 'next_page':
        return { check: steps('app.current', 1) };
      case 'prev_chapter':
      case 'prev_page':
        return { check: steps('app.current', -1) };
      case 'toggle_normal_mode':
        return { check: becomes('app.vim.mode', cursor ? 'reading' : 'normal') };
      case 'enter_visual_mode':
        return { check: becomes('app.vim.mode', kind === 'visual' ? 'normal' : 'visual') };
      case 'enter_visual_line_mode':
        return { check: becomes('app.vim.mode', 'visual-line') };
      case 'cancel':
        if (kind === 'visual') return { check: becomes('app.vim.mode', 'normal') };
        if (kind === 'normal') return { check: becomes('app.vim.mode', 'reading') };
        return { inert: 'there is nothing to cancel' };
      case 'start_search':
        return { check: becomes('app.prompt.kind', 'find') };
      case 'switch_focus':
        return { check: becomes('app.focus', 'nav') };
      case 'set_mark':
        return { check: becomes('app.awaitingMark', 'set') };
      case 'goto_mark':
        return { check: becomes('app.awaitingMark', 'goto') };
      // Going to a page by its number is a jump; turning pages is not.
      case 'jump_backward':
        return { pre: paged ? FAR_PAGE : [], check: all(changes('app.place'), becomes('app.jumps.forward', true)) };
      case 'jump_forward':
        return { pre: [...(paged ? FAR_PAGE : []), key('C-o'), settle], check: all(changes('app.place'), becomes('app.jumps.forward', false)) };
      case 'increase_margin':
        return paged ? undefined : { check: steps('app.prefs.measure', -4) };
      case 'decrease_margin':
        return paged ? undefined : { check: steps('app.prefs.measure', 4) };
      case 'toggle_raw_html':
        return paged ? { inert: 'a PDF has no HTML source' } : { check: flips('app.raw') };
      case 'repeat_find':
      case 'repeat_find_reverse':
        return cursor ? { pre: [key('0 f e ;'), settle], check: changes('page.caret') } : undefined;
      case 'pan_right':
        return { pre: [key('= = = ='), settle], check: changes('page.scrolled') };
      case 'pan_left':
        return { pre: [key('= = = ='), settle, key('L L'), settle], check: changes('page.scrolled') };
      case 'zoom_fit_width':
        return { pre: [key('= ='), settle], check: changes('app.prefs.pdf_zoom') };
      case 'copy_selection':
        return kind === 'visual'
          ? { check: all(copied(/\w/), says(/Copied/)) }
          : { check: says(/No text selected/) };
      case 'add_comment':
        return kind === 'visual'
          ? { check: (b, a) => say('the notes panel should open with a note to write', a.app.notes?.editing === true) }
          : { check: says(/Select some text/) };
      case 'open_highlight_palette':
        return kind === 'visual'
          ? { check: (b, a) => say('the highlight colours should open', Boolean(a.app.menu?.some((label) => label === 'Highlight'))) }
          : { check: says(/Select some text/) };
      case 'delete_comment':
        return { check: says(/no highlight or note here/) };
      case 'start_yank':
        return cursor ? { check: (b, a) => say('the yank should wait for its motion or copy the selection', a.app.vim.pending !== '' || a.app.flashed.length > 0 || a.app.vim.mode !== b.app.vim.mode) } : undefined;
      case 'zoom_in':
        return { check: grows('app.prefs.pdf_zoom') };
      case 'zoom_out':
        return { check: shrinks('app.prefs.pdf_zoom') };
      case 'zoom_reset':
        return { pre: [key('= ='), settle], check: becomes('app.prefs.pdf_zoom', 1) };
      case 'toggle_pdf_theming':
        return { check: flips('app.pdf.themed') };
      case 'synctex_inverse':
        return cursor ? { check: says(/SyncTeX/) } : undefined;
      case 'enter_comment_nav':
        return { check: (b, a) => say('the notes panel should open', a.app.notes !== null) };
      default:
        return undefined;
    }
  }

  if (kind === 'screen') {
    const here = LIST[name];
    if (action === 'cancel') return { check: becomes('app.view', 'reader') };
    if (name === 'help') {
      if (['move_down', 'scroll_half_down', 'scroll_page_down', 'go_bottom'].includes(action)) return { check: scrolls('help', 1) };
      if (['move_up', 'scroll_half_up', 'scroll_page_up', 'go_top'].includes(action)) {
        return { pre: [key('G'), settle], check: scrolls('help', -1) };
      }
      return undefined;
    }
    switch (action) {
      case 'move_down':
      case 'scroll_half_down':
      case 'scroll_page_down':
      case 'go_bottom':
        return { check: cursorChanges(here.replace('.', '')) };
      case 'move_up':
      case 'scroll_half_up':
      case 'scroll_page_up':
      case 'go_top':
        return { pre: [key('G'), settle], check: cursorChanges(here.replace('.', '')) };
      case 'select':
        if (name === 'history') return { pre: [key('j'), settle], check: all(becomes('app.view', 'reader'), changes('app.book')) };
        if (name === 'stats') return { pre: [key('G'), settle], check: all(becomes('app.view', 'reader'), changes('app.current')) };
        return undefined;
      case 'delete_entry':
        return name === 'history' ? { pre: [key('j'), settle], check: shrinks('page.rows.screen') } : undefined;
      case 'next_tab':
      case 'prev_tab':
        return name === 'appearance' ? { check: changes('page.focused') } : name === 'history' ? { check: changes('page.cursors') } : undefined;
      default:
        return undefined;
    }
  }

  if (name === 'notes') {
    switch (action) {
      case 'move_down':
      case 'scroll_half_down':
      case 'scroll_page_down':
      case 'go_bottom':
        return { check: cursorMoves('aside', 1) };
      case 'move_up':
      case 'scroll_half_up':
      case 'scroll_page_up':
      case 'go_top':
        return { pre: [key('G'), settle], check: cursorMoves('aside', -1) };
      case 'select':
        return { pre: [key('Tab'), settle, key('l'), settle, key('Tab'), settle], check: all(becomes('app.chapter', 0), changes('app.place')) };
      case 'delete_comment':
        return { check: (b, a) => say('a bookmark or a note should be removed', a.app.marks.length + a.app.annotations.length === b.app.marks.length + b.app.annotations.length - 1) };
      case 'export_comments':
        return { check: says(/Exported to/) };
      case 'start_search':
        return { check: (b, a) => say('the filter field should take the keyboard', /input/.test(a.page.field ?? '')) };
      case 'cancel':
        return { check: all(becomes('app.notes', null), becomes('app.focus', 'content')) };
      default:
        return undefined;
    }
  }

  if (name === 'search') {
    switch (action) {
      case 'move_down':
      case 'scroll_half_down':
      case 'scroll_page_down':
      case 'go_bottom':
        return { check: cursorMoves('aside', 1) };
      case 'move_up':
      case 'scroll_half_up':
      case 'scroll_page_up':
      case 'go_top':
        return { pre: [key('G'), settle], check: cursorMoves('aside', -1) };
      case 'select':
        return { check: all(becomes('app.chapter', 0), (b, a) => say('the word found should be marked in the text', a.app.found?.query === TEXT.rare)) };
      case 'start_search':
        return { check: (b, a) => say('the search field should take the keyboard', /input/.test(a.page.field ?? '')) };
      case 'cancel':
        return { check: all(becomes('app.search', false), becomes('app.focus', 'content')) };
      default:
        return undefined;
    }
  }

  return undefined;
}

// ── Cases from the keymap ──────────────────────────────────────

const keyName = (keys) => keys.join(' ');

/** One case for every key bound on every surface. On a screen or panel
    its own binding for a key comes before the global one; elsewhere the
    global one comes first, as in the terminal app. */
export function bindingCases(keymap) {
  const cases = [];
  for (const [name, surface] of Object.entries(SURFACES)) {
    const own = surface.kind === 'screen' || surface.kind === 'panel';
    const order = own ? [...surface.contexts, 'global'] : ['global', ...surface.contexts];
    const bound = new Map();
    for (const context of order) {
      for (const { keys, action } of keymap[context] ?? []) {
        if (typeof action === 'string' && !bound.has(keyName(keys))) bound.set(keyName(keys), { keys, action, context });
      }
    }
    for (const { keys, action, context } of bound.values()) {
      const expected = expectation(name, surface, action) ?? {};
      cases.push({
        id: `key/${name}/${keyName(keys)}`,
        surface: name,
        kind: 'key',
        title: `${keyName(keys)} → ${action}`,
        action,
        context,
        act: [key(keyName(keys))],
        ...expected,
      });
    }
  }
  return cases;
}

// ── Cases from what there is to click ──────────────────────────

/** Of things that look alike (the rows of a list), how many are clicked. */
const ALIKE = 2;

/** What clicking something should do, where the tests have an opinion. */
function clickExpectation(surface, control) {
  const label = control.label;
  if (/^Add a folder/.test(label)) {
    return {
      files: (world) => ({ 'chooser.txt': `${world.spare}\n` }),
      check: all((b, a) => say('the folder should join the library', a.app.folders.some((f) => f.endsWith('/spare'))), says(/Added spare/)),
    };
  }
  if (/^Add books/.test(label)) {
    return {
      files: (world) => ({ 'chooser.txt': `${world.spare}/vhs_twocol.pdf\n` }),
      check: all(grows('app.books.length'), says(/Added 1 book/)),
    };
  }
  if (label === 'Toggle sidebar') return { check: flips('app.sidebar') };
  if (label === 'Notes and bookmarks' && control.el.startsWith('main')) return { check: changes('app.notes') };
  if (/^Close|^Back to the book/.test(label) && control.el.includes('back')) return { check: changes('app.view') };
  if (label === 'Smaller text') return { check: steps('app.prefs.font_size', -1) };
  if (label === 'Larger text') return { check: steps('app.prefs.font_size', 1) };
  if (label === 'Tighter lines') return { check: steps('app.prefs.line_spacing', -0.05) };
  if (label === 'Looser lines') return { check: steps('app.prefs.line_spacing', 0.05) };
  if (label === 'Narrower margins') return { check: steps('app.prefs.measure', 4) };
  if (label === 'Wider margins') return { check: steps('app.prefs.measure', -4) };
  if (label === 'Justify text') return { check: flips('app.prefs.justify') };
  if (label === 'Drop caps') return { check: flips('app.prefs.drop_caps') };
  if (control.el.endsWith('button.theme')) return { check: (b, a) => say(`the theme should become ${label}`, a.app.prefs.theme === label || a.app.theme === label) };
  if (control.el.includes('.library') && control.el.endsWith('button.book')) {
    return surface === 'launch.broken'
      ? { check: all(becomes('app.view', 'library'), says(/Failed to load/)) }
      : { check: all(becomes('app.view', 'reader'), quiet) };
  }
  if (control.el.startsWith('div.menu')) {
    const menu = {
      'Keyboard shortcuts': becomes('app.view', 'help'),
      Appearance: becomes('app.view', 'appearance'),
      'Reading history': becomes('app.view', 'history'),
      'Book statistics': becomes('app.view', 'stats'),
      'Document statistics': becomes('app.view', 'stats'),
      Library: becomes('app.view', 'library'),
      'Zen mode': flips('app.zen'),
      'Notes and bookmarks': (b, a) => say('the notes panel should open', a.app.notes !== null),
      'Search the book': becomes('app.search', true),
      'Search the document': becomes('app.search', true),
      'Find in the chapter': becomes('app.prompt.kind', 'find'),
      'Find on the pages': becomes('app.prompt.kind', 'find'),
      'Go to page': becomes('app.prompt.kind', 'page'),
      'Find a book': becomes('app.prompt.kind', 'books'),
      'Next chapter': steps('app.current', 1),
      'Next page': steps('app.current', 1),
      'Hide contents': becomes('app.sidebar', false),
      'Show contents': becomes('app.sidebar', true),
      Copy: all(copied(/\w/), says(/Copied/)),
      'Write a note': (b, a) => say('a note should be open to write', a.app.notes?.editing === true),
      'Edit note': (b, a) => say('the note should be open to edit', a.app.notes?.editing === true),
      'Remove note': all(shrinks('app.annotations.length'), says(/Note removed/)),
      'Remove highlight': all(shrinks('app.annotations.length'), says(/Highlight removed/)),
      'Open this book': all(becomes('app.view', 'reader'), changes('app.book')),
      'Remove from the library': all(shrinks('app.books.length'), says(/Removed/)),
      'Back to the book': becomes('app.view', 'reader'),
      Close: changes('app.view'),
      'Close appearance': changes('app.view'),
      'Show the TeX source': says(/SyncTeX/),
    };
    const known = Object.entries(menu).find(([text]) => label === text || label.startsWith(`${text} `))?.[1];
    if (known) return { check: all(known, becomes('app.menu', null)) };
    if (/^Look up/.test(label)) return { check: (b, a) => say('the look-up panel should open', Boolean(a.app.lookup)) };
    if (/^Bookmark this place as/.test(label)) return { check: all(grows('app.marks.length'), says(/Bookmark \w set/)) };
    if (/^Order:/.test(label)) return { check: changes('app.prefs.library_sort') };
    if (/^Remove the folder|^Remove \//.test(label)) return { check: all(shrinks('app.folders.length'), says(/Removed/)) };
    if (/^(Highlight|Colour) /.test(label)) {
      return surface === 'menu.note'
        ? undefined
        : { check: (b, a) => say('the passage should be highlighted in the colour picked', a.app.annotations.some((n) => n.color === label.split(' ')[1].toLowerCase())) };
    }
  }
  return undefined;
}

/** One case for each thing there is to click on each surface: all of a
    menu, and the first few of things that look alike. */
export function clickCases(surveys) {
  const cases = [];
  for (const [name, controls] of Object.entries(surveys)) {
    const taken = new Map();
    for (const control of controls) {
      const inMenu = control.el.startsWith('div.menu');
      const count = taken.get(control.el) ?? 0;
      taken.set(control.el, count + 1);
      if (!inMenu && count >= ALIKE) continue;
      if (control.off) continue;
      // A menu open on a surface covers it: only the menu can be clicked.
      if (name.startsWith('menu.') && !inMenu) continue;
      const spot = { control: control.el, nth: control.nth };
      cases.push({
        id: `click/${name}/${control.el.replace(/[^a-z0-9.]+/gi, ' ').trim()} ${control.nth} ${control.label}`.slice(0, 110).trim(),
        surface: name,
        kind: 'click',
        title: `click “${control.label || control.el}”`,
        act: [{ click: spot }],
        ...(clickExpectation(name, control) ?? {}),
      });
    }
  }
  return cases;
}

// ── Flows written by hand ──────────────────────────────────────

/** A flow: steps from one of the surfaces, with what must hold after. */
const flow = (id, surface, title, act, check, more = {}) => ({ id: `flow/${id}`, surface, kind: 'flow', title, act, check, ...more });

const wordsPicked = (text) => (b, a) => say(`“${text}” should be selected; selected: “${a.page.selection}”`, a.page.selection.includes(text));
const hasMark = (name, text) => (b, a) =>
  say(`“${text}” should be marked as ${name}; marked: ${shown(a.page.marked[name] ?? [])}`, (a.page.marked[name] ?? []).some((t) => t.includes(text)));
const highlighted = (color) => (b, a) =>
  say(`there should be a ${color} highlight; there is ${shown(a.app.annotations)}`, a.app.annotations.some((n) => n.color === color));
const noted = (text) => (b, a) =>
  say(`there should be a note saying “${text}”; there is ${shown(a.app.annotations)}`, a.app.annotations.some((n) => n.color === null && n.text === text));

export function flows() {
  const lib = (name) => ({ el: `.library .book[data-book*="${name}"]` });
  return [
    // Finding in the chapter.
    flow('find/type', 'epub.top', '/ then a word marks every place it is', [key('/'), { type: TEXT.rare }, settle],
      all(becomes('app.found.count', 3), hasMark('find-current', TEXT.rare))),
    flow('find/keep', 'epub.top', '/ word Enter keeps the search and closes the line', [key('/'), { type: TEXT.rare }, key('Enter'), settle],
      all(becomes('app.prompt', null), becomes('app.found.count', 3), becomes('app.found.index', 1))),
    flow('find/next', 'epub.top', 'n goes to the next place found', [key('/'), { type: TEXT.rare }, key('Enter'), settle, key('n'), settle],
      all(becomes('app.found.index', 2), becomes('app.vim.mode', 'reading'))),
    flow('find/previous', 'epub.top', 'N goes to the place before, round the end', [key('/'), { type: TEXT.rare }, key('Enter'), settle, key('N'), settle],
      becomes('app.found.index', 3)),
    flow('find/cancel', 'epub.top', 'Esc while typing gives the search up and goes back', [key('C-d'), settle, key('/'), { type: TEXT.rare }, settle, key('Esc'), settle],
      all(becomes('app.prompt', null), becomes('app.found', null), (b, a) => say('the text should be back where it was', a.app.place.scrollTop > 0))),
    flow('find/clear', 'epub.top', 'Esc after a search clears its marks', [key('/'), { type: TEXT.rare }, key('Enter'), settle, key('Esc'), settle],
      all(becomes('app.found', null), (b, a) => say('no find marks should remain', !a.page.marked.find && !a.page.marked['find-current']))),
    flow('find/nothing', 'epub.top', '/ with a word that is nowhere says so', [key('/'), { type: 'qqqzzz' }, key('Enter'), settle],
      all(says(/Nothing found for/), becomes('app.found', null))),
    flow('find/blur', 'epub.top', 'clicking the text while typing keeps the search', [key('/'), { type: TEXT.rare }, settle, { click: { words: 'C1P01' } }, settle],
      all(becomes('app.prompt', null), becomes('app.found.count', 3))),

    // The cursor: counts, finds on the line, yanks.
    flow('vim/count', 'epub.normal', '3j moves three lines', [key('3 j'), settle], changes('page.caret')),
    flow('vim/find-char', 'epub.normal', 'f then a letter moves to it on the line', [key('0'), settle, key('f e'), settle], changes('page.caret')),
    flow('vim/repeat-find', 'epub.normal', '; repeats the last f', [key('0 f e'), settle, key(';'), settle], changes('page.caret')),
    flow('vim/yank-word', 'epub.normal', 'yw copies a word', [key('y w'), settle], copied(/\w+/)),
    flow('vim/yank-line', 'epub.normal', 'yy copies the line', [key('y y'), settle], copied(/\w+ \w+/)),
    flow('vim/yank-inner-word', 'epub.normal', 'yiw copies the word under the cursor', [key('y i w'), settle], copied(/^\w+$/)),
    flow('vim/visual-yank', 'epub.visual', 'y copies the selection and leaves visual mode', [key('y'), settle],
      all(copied(/\w/), becomes('app.vim.mode', 'normal'))),
    flow('vim/visual-inner-word', 'epub.normal', 'viw selects the word under the cursor', [key('v i w'), settle],
      all(becomes('app.vim.mode', 'visual'), grows('page.visual'))),
    flow('vim/visual-highlight', 'epub.visual', 'H then y highlights the selection yellow', [key('H'), { waitFor: '.menu' }, key('y'), settle],
      all(highlighted('yellow'), becomes('app.menu', null))),
    flow('vim/visual-note', 'epub.visual', 'a, text, Ctrl+Enter writes a note on the selection',
      [key('a'), { waitFor: 'aside textarea' }, { type: 'From visual mode' }, key('C-Enter'), settle], noted('From visual mode')),
    flow('vim/visual-lookup', 'epub.visual', 'Space l looks the selection up', [key('Space l'), { waitFor: 'aside .target' }, settle],
      (b, a) => say('the look-up panel should hold the selection', Boolean(a.app.lookup))),
    flow('vim/click-places-cursor', 'epub.normal', 'a click puts the cursor where it lands', [{ click: { words: 'C2P12' } }, settle], changes('page.caret')),
    flow('vim/esc-leaves', 'epub.normal', 'Esc leaves normal mode', [key('Esc'), settle], becomes('app.vim.mode', 'reading')),
    flow('vim/enter-on-link', 'epub.top', 'Enter follows the link under the cursor',
      [key('n'), settle, { click: { words: 'further down this chapter' } }, settle, key('Enter'), settle],
      (b, a) => say('the text should have moved to where the link leads', a.app.place.scrollTop > b.app.place.scrollTop + 200)),

    // Highlights and notes with the mouse selection.
    flow('mark/highlight-keys', 'epub.top', 'select, H, g highlights green', [{ pick: TEXT.phrase }, key('H'), { waitFor: '.menu' }, key('g'), settle],
      all(highlighted('green'), hasMark('mark-green', TEXT.phrase), becomes('page.selection', ''))),
    flow('mark/recolour', 'epub.annotated', 'H on a highlight offers to recolour it', [{ pick: TEXT.phrase }, key('H'), { waitFor: '.menu' }, key('b'), settle],
      all(highlighted('blue'), (b, a) => say('the highlight should be recoloured, not doubled', a.app.annotations.length === b.app.annotations.length))),
    flow('mark/remove-keys', 'epub.annotated', 'dd on a highlight removes it', [{ pick: TEXT.phrase }, key('d d'), settle],
      all(shrinks('app.annotations.length'), says(/Highlight removed/))),
    flow('mark/note-keys', 'epub.top', 'select, a, text, Ctrl+Enter writes a note',
      [{ pick: TEXT.other }, key('a'), { waitFor: 'aside textarea' }, { type: 'Written by keys' }, key('C-Enter'), settle],
      all(noted('Written by keys'), becomes('app.notes', null))),
    flow('mark/note-esc-saves', 'epub.top', 'Esc in a note keeps what was written',
      [{ pick: TEXT.other }, key('a'), { waitFor: 'aside textarea' }, { type: 'Kept on Esc' }, key('Esc'), settle], noted('Kept on Esc')),
    flow('mark/note-empty', 'epub.top', 'an empty note is not made', [{ pick: TEXT.other }, key('a'), { waitFor: 'aside textarea' }, key('C-Enter'), settle],
      all(becomes('app.annotations.length', 0), becomes('app.notes', null))),
    flow('mark/note-discard', 'epub.top', 'Discard drops the note being written',
      [{ pick: TEXT.other }, key('a'), { waitFor: 'aside textarea' }, { type: 'Thrown away' }, { click: { el: 'aside button', text: 'Discard' } }, settle],
      all(becomes('app.annotations.length', 0), becomes('app.notes', null))),
    flow('mark/note-edit', 'epub.annotated', 'a on a passage with a note edits it',
      [{ pick: TEXT.other }, key('a'), { waitFor: 'aside textarea' }, { type: ', and more' }, key('C-Enter'), settle], noted('A note on the bell, and more')),
    flow('mark/note-on-highlight', 'epub.annotated', 'a on a highlight says why it cannot take a note', [{ pick: TEXT.phrase }, key('a'), settle], says(/highlighted/)),
    flow('mark/copy', 'epub.top', 'c copies the mouse selection', [{ pick: TEXT.phrase }, key('c'), settle], all(copied(new RegExp(TEXT.phrase)), says(/Copied 14 characters/))),
    flow('mark/hover-note', 'epub.annotated', 'resting on a passage with a note shows the note', [{ point: { words: TEXT.other }, rest: 700 }, settle],
      (b, a) => say('a card with the note should show', a.page.screens.some((s) => s.includes('card')))),

    // Selecting with the mouse itself.
    flow('select/drag', 'epub.top', 'a drag over words selects them', [{ realdrag: { words: 'C1P01', at: [0, 0.5] }, to: { words: 'C1P01', at: [1, 0.5] } }, settle],
      wordsPicked('C1P01')),
    flow('select/double-click', 'epub.top', 'a double click selects a word', [{ realclick: { words: 'C1P01' }, times: 2 }, settle], wordsPicked('C1P01')),
    flow('select/drag-copy', 'epub.top', 'c copies what a drag selected',
      [{ realdrag: { words: 'C1P01', at: [0, 0.5] }, to: { words: 'C1P01', at: [1, 0.5] } }, settle, key('c'), settle], copied(/C1P01/)),
    flow('select/click-clears', 'epub.top', 'a click elsewhere drops the selection', [{ pick: TEXT.phrase }, { realclick: { words: 'C1P08' } }, settle], becomes('page.selection', '')),

    // Bookmarks.
    flow('bookmark/set', 'epub', 'm then a letter sets a bookmark', [key('m q'), settle], all(grows('app.marks.length'), says(/Bookmark q set/), becomes('app.awaitingMark', null))),
    flow('bookmark/goto', 'epub.annotated', '` then the letter goes to the bookmark', [key('l'), settle, key('` a'), settle],
      all(becomes('app.chapter', 0), becomes('app.jumps.back', true))),
    flow('bookmark/goto-quote', 'epub.annotated', "' then the letter goes to the bookmark too", [key('l'), settle, key("' a"), settle], becomes('app.chapter', 0)),
    flow('bookmark/missing', 'epub', '` with a letter never set says so', [key('` z'), settle], says(/no bookmark z/)),
    flow('bookmark/list', 'epub', '` twice opens the list of bookmarks', [key('` `'), settle], (b, a) => say('the notes panel should open', a.app.notes !== null)),
    flow('bookmark/cancel', 'epub', 'Esc after m sets nothing', [key('m Esc'), settle, key('j'), settle],
      all(becomes('app.awaitingMark', null), becomes('app.marks.length', 0), down)),
    flow('bookmark/replace', 'epub.annotated', 'setting a letter again moves the bookmark', [key('l'), settle, key('m a'), settle],
      all(becomes('app.marks.length', 1), changes('app.marks'))),

    // Links, notes of the book, pictures.
    flow('link/within', 'epub.top', 'a click on a link within the chapter goes there', [{ click: { el: '.prose a', text: 'further down' } }, settle],
      all(becomes('app.chapter', 0), (b, a) => say('the text should move down to the link’s target', a.app.place.scrollTop > b.app.place.scrollTop + 200), becomes('app.jumps.back', true))),
    flow('link/across', 'epub.top', 'a click on a link to another chapter opens it at the section', [{ click: { el: '.prose a', text: 'a section of the next chapter' } }, settle],
      all(becomes('app.chapter', 1), (b, a) => say('the text should be at the section, not the top', a.app.place.scrollTop > 200))),
    flow('link/back', 'epub.top', 'Ctrl+o comes back from a link', [{ click: { el: '.prose a', text: 'a section of the next chapter' } }, settle, key('C-o'), settle],
      all(becomes('app.chapter', 0), becomes('app.jumps.forward', true))),
    flow('link/forward', 'epub.top', 'Ctrl+i goes forward again', [{ click: { el: '.prose a', text: 'a section of the next chapter' } }, settle, key('C-o'), settle, key('C-i'), settle],
      becomes('app.chapter', 1)),
    flow('link/outside', 'epub.top', 'a click on a link to the web opens the browser', [{ click: { el: '.prose a', text: 'the web' } }, settle],
      all(opened(/https:\/\/example\.com\/companion/), stays('app.place'))),
    flow('link/preview', 'epub.top', 'resting on a link shows where it leads', [{ point: { el: '.prose a', text: 'further down' }, rest: 700 }, settle],
      (b, a) => say('a preview card should show', a.page.screens.some((s) => s.includes('card')))),
    flow('link/note-preview', 'epub.top', 'resting on a note’s number shows the note', [{ point: { el: '.prose a', text: '1' }, rest: 700 }, settle],
      (b, a) => say('a preview card should show', a.page.screens.some((s) => s.includes('card')))),
    flow('picture/open', 'epub.top', 'a click on a picture opens it', [{ click: { el: '.prose img' } }, settle], changes('app.picture')),
    flow('picture/zoom-key', 'image', '= zooms the picture', [key('='), settle], changes('page.picture')),
    flow('picture/zoom-wheel', 'image', 'the wheel zooms the picture', [{ wheel: { el: '.frame img' }, by: -120 }, settle], changes('page.picture')),
    flow('picture/pan', 'image', 'zoomed, h and l move the picture', [key('= ='), settle, key('l'), settle], changes('page.picture')),
    flow('picture/reset', 'image', '0 puts the picture back', [key('= ='), settle, key('0'), settle], stays('page.picture')),
    flow('picture/close-esc', 'image', 'Esc closes the picture', [key('Esc'), settle], becomes('app.picture', null)),
    flow('picture/close-q', 'image', 'q closes the picture and not the reader', [key('q'), settle], becomes('app.picture', null)),
    flow('picture/close-click', 'image', 'a click beside the picture closes it', [{ click: { el: '.frame', at: [0.02, 0.5] } }, settle], becomes('app.picture', null)),

    // The contents list.
    flow('contents/click', 'epub', 'a click on a contents entry opens it', [{ click: { el: 'nav button.title', text: 'The Long Road' } }, settle], becomes('app.chapter', 2)),
    flow('contents/click-section', 'epub', 'a click on a section goes to it within its chapter', [{ click: { el: 'nav button.title', text: 'The Harbour' } }, settle],
      all(becomes('app.chapter', 0), (b, a) => say('the text should be at the section, not the top', a.app.place.scrollTop > 200))),
    flow('contents/enter', 'epub.contents', 'j then Enter opens the entry under the cursor', [key('G'), settle, key('Enter'), settle], becomes('app.chapter', 3)),
    flow('contents/seek', 'epub.contents', '/ then words moves the cursor to the entry', [key('/'), { type: 'long road' }, key('Enter'), settle],
      (b, a) => say('the cursor should be on The Long Road', /Long Road/.test(cursorIn(a, 'nav')?.text ?? ''))),
    flow('contents/seek-cancel', 'epub.contents', 'Esc while typing puts the cursor back', [key('/'), { type: 'long road' }, settle, key('Esc'), settle],
      all(becomes('app.prompt', null), stays('page.cursors'))),
    flow('contents/library-button', 'epub', 'the Library button opens the library', [{ click: { el: 'nav button.back' } }, settle], becomes('app.view', 'library')),
    flow('contents/follows-reading', 'epub', 'the contents list marks the chapter being read', [key('l'), settle],
      (b, a) => say(`the entry marked should be The Long Road; marked: ${shown(a.page.current)}`, a.page.current.some((row) => /Long Road/.test(row)))),

    // The library.
    flow('library/open-enter', 'library', 'Enter opens the book under the cursor', [key('Enter'), { waitFor: 'main .scroll' }, settle], all(becomes('app.view', 'reader'), changes('app.book'))),
    flow('library/seek', 'library', '/ then words moves the cursor to the book', [key('/'), { type: 'digital' }, key('Enter'), settle],
      (b, a) => say('the cursor should be on The Digital Frontier', /digital_frontier/.test(a.app.shelf ?? ''))),
    flow('library/seek-missing', 'library', '/ with words no book has says so', [key('/'), { type: 'qqqzzz' }, key('Enter'), settle], says(/Nothing found/)),
    flow('library/drop-folder', 'library', 'a folder dropped on the window joins the library', [],
      all((b, a) => say('the folder should be listed', a.app.folders.some((f) => f.endsWith('/spare'))), grows('app.books.length'), says(/Added spare/)),
      { act: (world) => [{ files: 'enter' }, settle, { drop: [world.spare] }, settle] }),
    flow('library/drop-hint', 'library', 'files dragged over the window show where they will go', [{ files: 'enter' }, settle], becomes('app.dropping', true)),
    flow('library/drop-leave', 'library', 'the hint goes when the files leave', [{ files: 'enter' }, settle, { files: 'leave' }, settle], becomes('app.dropping', false)),
    flow('library/drop-not-a-book', 'library', 'a file that is not a book is refused with a reason', [], all(stays('app.books.length'), says(/not a folder or a book/)),
      { act: (world) => [{ drop: [`${world.spare}/notes.txt`] }, settle] }),
    flow('library/drop-on-book', 'epub', 'a book dropped while reading goes on the shelf', [], all(grows('app.books.length'), says(/Added 1 book/)),
      { act: (world) => [{ drop: [`${world.spare}/vhs_twocol.pdf`] }, settle] }),
    flow('library/remove-undo', 'library', 'a removed book comes back when its folder is added again', [], all(stays('app.books.length')),
      { act: (world) => [key('d d'), settle, { drop: [world.library] }, settle] }),
    flow('library/sort-cycle', 'library', 'S three times comes back to the first order', [key('S S S'), settle], stays('app.prefs.library_sort')),
    flow('library/open-pdf', 'library', 'a click on a PDF opens it', [{ click: lib('test_comprehensive') }, { waitFor: '.pdf .page' }, settle],
      all(becomes('app.view', 'reader'), (b, a) => say('the PDF should be open', a.app.pdf !== null))),
    flow('library/resume', 'library.book', 'coming back to the book finds the place it was left at', [key('Esc'), settle],
      all(becomes('app.view', 'reader'), becomes('app.chapter', 1), (b, a) => say('the text should still be scrolled', a.app.place.scrollTop > 0))),

    // The screens over the reader.
    flow('help/esc', 'help', 'Esc closes the shortcuts', [key('Esc'), settle], becomes('app.view', 'reader')),
    flow('help/from-library', 'library', '? opens the shortcuts from the library and Esc returns to it', [key('?'), settle, key('Esc'), settle], becomes('app.view', 'library')),
    flow('history/open-other', 'history', 'j then Enter opens the book read before', [key('j'), settle, key('Enter'), { waitFor: '.prose .run' }, settle],
      all(becomes('app.view', 'reader'), (b, a) => say('The Digital Frontier should open', /digital_frontier/.test(a.app.book)))),
    flow('history/click', 'history', 'a click on a row opens that book', [{ click: { el: '.history .row', text: 'Digital Frontier' } }, { waitFor: '.prose .run' }, settle],
      (b, a) => say('The Digital Frontier should open', /digital_frontier/.test(a.app.book))),
    flow('history/tabs', 'history', 'Tab shows every library and Tab again this one', [key('Tab'), settle, key('Tab'), settle], stays('page.cursors')),
    flow('history/forget', 'history', 'dd forgets a book, which stays on the shelf', [key('j'), settle, key('d d'), settle],
      all(shrinks('page.rows.screen'), stays('app.books.length'))),
    flow('stats/jump', 'stats', 'G then Enter goes to the last chapter', [key('G'), settle, key('Enter'), settle], all(becomes('app.view', 'reader'), becomes('app.chapter', 3))),
    flow('stats/click', 'stats', 'a click on a chapter goes to it', [{ click: { el: '.stats .row', text: 'The Long Road' } }, settle],
      all(becomes('app.view', 'reader'), becomes('app.chapter', 2))),
    flow('appearance/font-preview', 'appearance', 'j previews the next typeface without keeping it', [key('j'), settle],
      all(changes('app.font'), stays('app.prefs.font'))),
    flow('appearance/font-keep', 'appearance', 'j then Enter keeps the typeface', [key('j'), settle, key('Enter'), settle], changes('app.prefs.font')),
    flow('appearance/font-cancel', 'appearance', 'j then Esc gives the typeface up', [key('j'), settle, key('Esc'), settle],
      all(becomes('app.view', 'reader'), stays('app.prefs.font'), stays('app.font'))),
    flow('appearance/theme-keys', 'appearance', 'Tab, l, Enter picks the next theme', [key('Tab'), settle, key('l'), settle, key('Enter'), settle], changes('app.theme')),
    flow('appearance/theme-cancel', 'appearance', 'a theme previewed and not kept is given up on Esc', [key('Tab'), settle, key('l'), settle, key('Esc'), settle], stays('app.theme')),
    flow('appearance/size-keys', 'appearance', 'Tab twice, then l makes the text larger', [key('Tab Tab'), settle, key('l'), settle], steps('app.prefs.font_size', 1)),
    flow('appearance/size-floor', 'appearance', 'the text size stops at its smallest', [key('Tab Tab'), settle, ...Array(10).fill(key('h')), settle], becomes('app.prefs.font_size', 12)),
    flow('appearance/switch-keys', 'appearance', 'on the Justify switch, Enter flips it', [key('Tab Tab'), settle, key('j j j'), settle, key('Enter'), settle], flips('app.prefs.justify')),
    flow('appearance/installed', 'appearance', 'the installed fonts can be searched and one picked',
      [{ click: { el: '.appearance button.row', text: 'Any installed font' } }, { waitFor: '.appearance input' }, { type: 'mono' }, settle, { click: { el: '.appearance .installed button' } }, settle],
      changes('app.prefs.font')),
    flow('appearance/persists', 'appearance', 'a setting changed is written to reader.toml', [{ click: { el: '.appearance button.step', nth: 1 } }, { wait: 700 }, settle],
      (b, a, x) => say('reader.toml should have font_size = 19', /font_size\s*=\s*19/.test(x.read('config/bookokrat/reader.toml') ?? ''))),

    // Panels beside the text.
    flow('notes/open-empty', 'epub', 'Space a on a book with no notes says how to make one', [key('Space a'), settle],
      (b, a) => say('the panel should open', a.app.notes !== null)),
    flow('notes/jump-note', 'notes', 'Enter on a note goes to its passage from another chapter',
      [key('Tab'), settle, key('l'), settle, key('Tab'), settle, key('G'), settle, key('Enter'), settle], all(becomes('app.chapter', 0), becomes('app.jumps.back', true))),
    flow('notes/click-row', 'notes', 'a click on a row goes to its place', [{ click: { el: 'aside .row', nth: 1 } }, settle], quiet),
    flow('notes/copy', 'notes', 'y copies the row under the cursor', [key('G'), settle, key('y'), settle], copied(/\w/)),
    flow('notes/edit', 'notes', 'e on a note opens it to edit', [key('G'), settle, key('e'), { waitFor: 'aside textarea' }, settle], becomes('app.notes.editing', true)),
    flow('notes/filter', 'notes', '/ then words narrows the list', [key('/'), { waitFor: 'aside input' }, { type: 'bell' }, settle], shrinks('page.rows.panel')),
    flow('notes/filter-clear', 'notes', 'Esc in the filter shows everything again', [key('/'), { waitFor: 'aside input' }, { type: 'bell' }, settle, key('Esc'), settle], stays('page.rows.panel')),
    flow('notes/export', 'notes', 'Space e exports the notes to a file', [key('Space e'), settle],
      all(says(/Exported to/), (b, a, x) => say('a file of notes should be written', x.files.some((f) => /\.(md|txt)$/.test(f) && !['clipboard.txt', 'probes.txt', 'opened.txt', 'errors.txt'].includes(f))))),
    flow('notes/export-button', 'notes', 'the Export button does the same', [{ click: { el: 'aside button', text: 'Export' } }, settle], says(/Exported to/)),
    flow('notes/tab-out', 'notes', 'Tab gives the keyboard back to the text and the panel stays', [key('Tab'), settle, key('j'), settle],
      all(becomes('app.focus', 'content'), (b, a) => say('the panel should stay open', a.app.notes !== null), down)),
    flow('notes/tab-back', 'notes', 'Tab from the text returns to the panel', [key('Tab'), settle, key('Tab'), settle], becomes('app.focus', 'notes')),
    flow('notes/q', 'notes', 'q closes the panel and not the reader', [key('q'), settle], becomes('app.notes', null)),
    flow('search/type', 'epub', 'Space F, words, Enter lists every place in the book', [key('Space F'), { waitFor: 'aside input' }, { type: TEXT.rare }, key('Enter'), { waitFor: 'aside .row' }, settle],
      (b, a) => say('five results should be listed', a.page.rows.panel === 5)),
    flow('search/nothing', 'epub', 'a search that finds nothing says so', [key('Space F'), { waitFor: 'aside input' }, { type: 'qqqzzz' }, key('Enter'), settle],
      (b, a) => say('the panel should stay open, with no rows', a.app.search === true && a.page.rows.panel === 0)),
    flow('search/jump', 'search', 'G then Enter goes to the last result', [key('G'), settle, key('Enter'), settle],
      all(becomes('app.chapter', 2), becomes('app.found.query', TEXT.rare), becomes('app.jumps.back', true))),
    flow('search/click', 'search', 'a click on a result goes to it', [{ click: { el: 'aside .row', nth: 3 } }, settle], becomes('app.chapter', 2)),
    flow('search/reopen', 'search', 'Space f after closing brings the results back', [key('Esc'), settle, key('Space f'), { waitFor: 'aside .row' }, settle],
      all(becomes('app.search', true), stays('page.rows.panel'))),
    flow('search/fresh', 'search', 'Space F starts again with an empty field', [key('Esc'), settle, key('Space F'), { waitFor: 'aside input' }, settle],
      all(becomes('app.search', true), shrinks('page.rows.panel'))),
    flow('search/refine', 'search', '/ returns to the field to change the words', [key('/'), settle, { type: 'x' }, key('Enter'), settle], shrinks('page.rows.panel')),
    flow('lookup/run', 'lookup', 'Enter runs the target under the cursor and shows its answer', [key('Enter'), settle],
      (b, a) => say(`the panel should show “Looked up: ${TEXT.phrase}”`, a.app.lookup === TEXT.phrase && a.page.html !== b.page.html)),
    flow('lookup/hotkey', 'lookup', 'a target’s own key runs it', [key('e'), settle], changes('page.html')),
    flow('lookup/away', 'lookup', 'a target that opens elsewhere says it was launched and closes the panel', [key('a'), settle], all(says(/Launched Away/), becomes('app.lookup', null))),
    flow('lookup/move', 'lookup', 'j moves between targets', [key('j'), settle], changes('page.html')),
    flow('lookup/scroll', 'lookup', 'a long answer scrolls with j', [key('l'), settle, key('j j j'), settle], changes('page.scrolled')),
    flow('lookup/click', 'lookup', 'a click on a target runs it', [{ click: { el: 'aside .target', text: 'Echo' } }, settle], changes('page.html')),
    flow('lookup/esc', 'lookup', 'Esc closes the panel', [key('Esc'), settle], all(becomes('app.lookup', null), becomes('app.focus', 'content'))),
    flow('lookup/none', 'epub', 'Space l with nothing selected says to select first', [key('Space l'), settle], says(/select/i)),
    flow('lookup/word-menu', 'epub.top', 'right click on a word offers to look it up', [{ menu: { words: 'C1P01' } }, settle],
      (b, a) => say('the menu should offer to look the word up', Boolean(a.app.menu?.some((label) => /^Look up “C1P01”/.test(label))))),

    // Menus by keyboard.
    flow('menu/other-word', 'epub.top', 'right click on a word away from the selection is about that word', [{ pick: TEXT.phrase }, { menu: { words: 'C1P01' } }, settle],
      (b, a) => say(`the menu should offer to look up “C1P01”; it offers ${a.app.menu?.[0]}`, /C1P01/.test(a.app.menu?.[0] ?? ''))),
    flow('menu/keys', 'menu.text', 'j and Enter choose the first thing in a menu', [key('j'), settle, key('Enter'), settle],
      all(becomes('app.menu', null), (b, a) => say('the word should be looked up', a.app.lookup === 'C1P01'))),
    flow('menu/keys-second', 'menu.text', 'j twice and Enter choose the second', [key('j j'), settle, key('Enter'), settle], all(becomes('app.menu', null), copied(/C1P01/))),
    flow('menu/esc', 'menu.text', 'Esc closes a menu and does nothing else', [key('Esc'), settle], all(becomes('app.menu', null), stays('app.view'))),
    flow('menu/away', 'menu.text', 'a click beside a menu closes it', [{ click: [5, 5] }, settle], becomes('app.menu', null)),
    flow('menu/keys-do-not-leak', 'menu.text', 'a key with no meaning in a menu does not reach the book', [key('l'), settle], all(stays('app.chapter'), (b, a) => say('the menu should stay', a.app.menu !== null))),

    // The leader sheet.
    flow('leader/sheet', 'epub', 'Space lists what can follow it', [key('Space'), settle], (b, a) => say('the sheet should show', a.page.screens.some((s) => s.includes('sheet')))),
    flow('leader/esc', 'epub', 'Esc gives the Space up', [key('Space'), settle, key('Esc'), settle],
      all((b, a) => say('the sheet should go', !a.page.screens.some((s) => s.includes('sheet'))), becomes('app.keys', []))),
    flow('leader/unknown', 'epub', 'a key that follows nothing gives the Space up', [key('Space'), settle, key('Q'), settle],
      (b, a) => say('the sheet should go', !a.page.screens.some((s) => s.includes('sheet')))),
    flow('leader/waits', 'epub', 'the sheet waits for as long as it takes', [key('Space'), { wait: 1500 }, key('z'), settle], flips('app.zen')),
    flow('sequence/timeout', 'epub', 'a g left alone is forgotten after a second', [key('g'), { wait: 1300 }, key('g'), { wait: 1300 }, settle], stays('app.place')),

    // Zen mode, the sidebar, the window.
    flow('zen/keys-work', 'epub', 'in zen mode the reading keys still work', [key('C-z'), settle, key('l'), settle], all(becomes('app.zen', true), becomes('app.chapter', 2))),
    flow('zen/tab-leaves', 'epub', 'Tab in zen mode brings the contents back', [key('C-z'), settle, key('Tab'), settle], all(becomes('app.zen', false), becomes('app.focus', 'nav'))),
    flow('zen/message', 'epub', 'a message is shown in zen mode too', [key('C-z'), settle, key('m q'), settle],
      all(says(/Bookmark q set/), (b, a) => say('the message should be on the page', a.page.status.some((s) => /Bookmark q set/.test(s))))),
    flow('sidebar/hide-shrinks', 'epub', 'the sidebar button hides the contents and keeps the place', [{ click: { el: 'main header button', nth: 0 } }, settle],
      all(becomes('app.sidebar', false), stays('app.chapter'))),
    flow('sidebar/tab-shows', 'epub', 'Tab shows a hidden sidebar', [{ click: { el: 'main header button', nth: 0 } }, settle, key('Tab'), settle],
      all(becomes('app.sidebar', true), becomes('app.focus', 'nav'))),
    flow('sidebar/width-floor', 'epub', 'the sidebar stops narrowing at its least width', [...Array(8).fill(key('<')), settle], becomes('app.prefs.nav_width', 180)),
    flow('focus/click-text', 'epub.contents', 'a click on the text gives it the keyboard', [{ click: { words: 'C2P12' } }, settle], becomes('app.focus', 'content')),
    flow('focus/click-contents', 'epub', 'a click on a contents entry gives the list the keyboard', [{ click: { el: 'nav button.title', text: 'The End' } }, settle],
      all(becomes('app.focus', 'nav'), becomes('app.chapter', 3))),
    flow('window/blur', 'menu.text', 'the window losing the keyboard closes an open menu', [{ blur: true }, settle], becomes('app.menu', null)),
    flow('window/blur-sequence', 'epub', 'the window losing the keyboard forgets a half-typed command', [key('Space'), settle, { blur: true }, settle], becomes('app.keys', [])),
    flow('place/saved', 'epub', 'the place is written down soon after scrolling', [key('C-d'), { wait: 900 }, settle],
      (b, a, x) => say('bookmarks.json should name the book', /companion\.epub/.test(x.find('data', 'bookmarks.json') ?? ''))),
    flow('raw/esc', 'epub', 'Esc leaves the HTML source', [key('s s'), settle, key('Esc'), settle], becomes('app.raw', false)),
    flow('raw/next-chapter', 'epub', 'the HTML source is left behind on changing chapter', [key('s s'), settle, key('l'), settle], all(becomes('app.raw', false), becomes('app.chapter', 2))),
    flow('chapter/first-has-no-previous', 'epub.top', 'h on the first chapter stays put, quietly', [key('h'), settle], all(becomes('app.chapter', 0), quiet)),
    flow('chapter/last-has-no-next', 'epub', 'l on the last chapter stays put, quietly', [key('l l'), settle, key('l'), settle], all(becomes('app.chapter', 3), quiet)),
    flow('scroll/hold', 'epub', 'j held down keeps scrolling', [{ keys: 'j', hold: 600 }, settle],
      (b, a) => say('the text should move well over a line', a.app.place.scrollTop - b.app.place.scrollTop > 150 || a.app.current > b.app.current)),

    // Starting the reader, and what it remembers from last time.
    flow('launch/empty', 'library.empty', 'started with nothing, the reader shows an empty library', [],
      (b) => say(`the library should show, empty; view ${b.app.view}, ${b.app.books.length} books`, b.app.view === 'library' && b.app.books.length === 0)),
    flow('launch/missing', 'launch.missing', 'started with a file that is not there, the reader says so', [],
      (b) => say(`the library should show and a message name the file; shown: ${shown(b.app.message)}`, b.app.view === 'library' && /nowhere\.epub/.test(b.app.message?.text ?? ''))),
    flow('launch/broken', 'launch.broken', 'started with a broken book, the reader says so and stays usable', [key('?'), settle],
      all((b) => say(`an error should name the trouble; shown: ${shown(b.app.message)}`, b.app.message?.error === true), becomes('app.view', 'help'))),
    flow('launch/html', 'launch.html', 'a web page opens as a book and scrolls', [key('C-d'), settle], all((b) => say('the page should be open', /page\.html$/.test(b.app.book ?? '')), down)),
    flow('launch/html-search', 'launch.html', 'a web page can be searched', [key('/'), { type: 'C9P20' }, key('Enter'), settle], becomes('app.found.count', 1)),
    flow('persist/place', 'epub', 'the place in a book is there after a restart', [{ wait: 900 }],
      (b, a) => say(`the book should reopen in chapter ${b.app.chapter} near ${b.app.place.scrollTop}; it is in ${a.app.chapter} at ${a.app.place?.scrollTop}`,
        a.app.book === b.app.book && a.app.chapter === b.app.chapter && Math.abs(a.app.place.scrollTop - b.app.place.scrollTop) < 60),
      { again: { steps: [{ waitFor: '.prose .run' }, settle] } }),
    flow('persist/place-on-quit', 'epub', 'q writes the place down on the way out', [key('C-d'), { wait: 250 }, key('q')],
      (b, a) => say(`the book should reopen further on than ${b.app.place.scrollTop}; it is at ${a.app.place?.scrollTop}`, a.app.chapter === b.app.chapter && a.app.place.scrollTop > b.app.place.scrollTop + 100),
      { again: { steps: [{ waitFor: '.prose .run' }, settle] } }),
    flow('persist/text-size', 'appearance', 'a text size chosen is there after a restart', [{ click: { el: '.appearance button.step', nth: 1 } }, { wait: 700 }],
      becomes('app.prefs.font_size', 19), { again: { steps: [{ waitFor: '.prose .run' }, settle] } }),
    flow('persist/theme', 'appearance', 'a theme chosen is there after a restart', [{ click: { el: '.appearance button.theme[aria-label="Nord"]' } }, { wait: 700 }],
      becomes('app.theme', 'Nord'), { again: { steps: [{ waitFor: '.prose .run' }, settle] } }),
    flow('persist/notes', 'epub.annotated', 'highlights, notes and bookmarks are there after a restart', [{ wait: 300 }],
      all(becomes('app.annotations.length', 2), becomes('app.marks.length', 1), hasMark('mark-yellow', TEXT.phrase)),
      { again: { steps: [{ waitFor: '.prose .run' }, settle] } }),
    flow('persist/shelf', 'library', 'a book taken off the shelf stays off after a restart', [key('d d'), settle],
      (b, a) => say(`the shelf should have ${b.app.books.length - 1} books; it has ${a.app.books.length}`, a.app.books.length === b.app.books.length - 1),
      { again: { steps: [{ waitFor: '.library .book' }, settle] } }),
    flow('persist/sort', 'library', 'the order of the library is there after a restart', [key('S'), { wait: 700 }],
      becomes('app.prefs.library_sort', 'recent'), { again: { steps: [{ waitFor: '.library .book' }, settle] } }),
    flow('persist/pdf-place', 'pdf', 'the page of a PDF is there after a restart', [{ wait: 900 }], becomes('app.pdf.page', 2),
      { again: { steps: [{ waitFor: '.pdf .page' }, settle] } }),
    flow('persist/pdf-zoom', 'pdf', 'the zoom of a PDF is there after a restart', [key('= ='), { wait: 700 }], grows('app.prefs.pdf_zoom'),
      { again: { steps: [{ waitFor: '.pdf .page' }, settle] } }),

    // The person's own key bindings and themes.
    flow('custom/key', 'epub', 'a key bound in keybindings.toml does what it is bound to', [key('x'), settle], steps('app.chapter', 1),
      { files: { 'config/bookokrat/keybindings.toml': 'content."x" = "next_chapter"\n' } }),
    flow('custom/unbound', 'epub', 'a key bound to nop does nothing', [key('l'), settle], stays('app.chapter'),
      { files: { 'config/bookokrat/keybindings.toml': 'content."l" = "nop"\n' } }),
    flow('custom/bad-file', 'epub', 'Ctrl+r says what is wrong with keybindings.toml', [key('C-r'), settle], says(/keybindings\.toml/),
      { files: { 'config/bookokrat/keybindings.toml': 'content."x" = "no_such_command"\n' } }),
    flow('custom/theme', 'appearance', 'a theme from config.yaml can be chosen', [{ click: { el: '.appearance button.theme[aria-label="Test Tide"]' } }, settle],
      becomes('app.theme', 'Test Tide')),

    // PDFs.
    flow('pdf/select', 'pdf.top', 'a drag over text selects it', [{ drag: { words: TEXT.pdfPhrase, at: [0, 0.5] }, to: { words: TEXT.pdfPhrase, at: [1, 0.5] } }, settle], grows('page.picked')),
    flow('pdf/select-copy', 'pdf.top', 'Ctrl+c copies the selection',
      [{ drag: { words: TEXT.pdfPhrase, at: [0, 0.5] }, to: { words: TEXT.pdfPhrase, at: [1, 0.5] } }, settle, key('C-c'), settle], copied(/Comprehensive/)),
    flow('pdf/select-word', 'pdf.top', 'a double click selects a word', [{ dblclick: { words: 'Comprehensive' } }, settle], grows('page.picked')),
    flow('pdf/highlight', 'pdf.normal', 'v, w, H, y highlights from the cursor', [key('v w w'), settle, key('H'), { waitFor: '.menu' }, key('y'), settle], highlighted('yellow')),
    flow('pdf/highlight-menu', 'pdf.top', 'a selection is highlighted from its menu',
      [{ drag: { words: TEXT.pdfPhrase, at: [0, 0.5] }, to: { words: TEXT.pdfPhrase, at: [1, 0.5] } }, settle, { menu: { words: 'Comprehensive' } }, { waitFor: '.menu' },
        { click: { el: '.menu button.swatch', nth: 1 } }, settle], highlighted('green')),
    flow('pdf/note', 'pdf.top', 'select, a, text, Ctrl+Enter writes a note on the page',
      [{ drag: { words: TEXT.pdfPhrase, at: [0, 0.5] }, to: { words: TEXT.pdfPhrase, at: [1, 0.5] } }, settle, key('a'), { waitFor: 'aside textarea' }, { type: 'On a page' }, key('C-Enter'), settle],
      noted('On a page')),
    flow('pdf/goto-page', 'pdf.top', 'Space g, a number, Enter goes to that page', [key('Space g'), { type: '7' }, key('Enter'), settle], all(becomes('app.pdf.page', 6), becomes('app.jumps.back', true))),
    flow('pdf/goto-page-bad', 'pdf.top', 'a page that is not there is refused with a reason', [key('Space g'), { type: '999' }, key('Enter'), settle], all(says(/no page 999/), stays('app.pdf.page'))),
    flow('pdf/goto-page-esc', 'pdf.top', 'Esc gives the page number up', [key('Space g'), { type: '7' }, key('Esc'), settle], all(becomes('app.prompt', null), stays('app.pdf.page'))),
    flow('pdf/find', 'pdf.top', '/ then words finds them on the pages', [key('/'), { type: 'Introduction' }, key('Enter'), settle], becomes('app.found.query', 'Introduction')),
    flow('pdf/find-next', 'pdf.top', 'n goes to the next place found', [key('/'), { type: 'Introduction' }, key('Enter'), settle, key('n'), settle], changes('app.place')),
    flow('pdf/find-nothing', 'pdf.top', 'words that are nowhere say so', [key('/'), { type: 'qqqzzz' }, key('Enter'), settle], says(/Nothing found/)),
    flow('pdf/zoom-keeps-page', 'pdf', 'zooming stays on the page', [key('= ='), settle], stays('app.pdf.page')),
    flow('pdf/pan', 'pdf', 'zoomed in, L moves the page sideways', [key('= = = ='), settle, key('L'), settle], changes('page.scrolled')),
    flow('pdf/spread', 'pdf', 'Space D shows two pages side by side and back', [key('Space D'), settle, key('Space D'), settle], stays('app.prefs.pdf_spread')),
    flow('pdf/theming-saved', 'pdf', 'I shows the page in its own colours', [key('I'), settle], all(becomes('app.pdf.themed', false), (b, a) => say('the status line should say so', a.page.status.some((s) => /original colours/.test(s))))),
    flow('pdf/synctex-click', 'pdf.top', 'Ctrl+click names the TeX source of the place', [{ click: { words: 'Comprehensive' }, ctrl: true }, settle], says(/SyncTeX: test_comprehensive\.tex:\d+/)),
    flow('pdf/synctex-key', 'pdf.normal', 'gd names the TeX source of the cursor', [key('g d'), settle], says(/SyncTeX: test_comprehensive\.\w+:\d+/)),
    flow('pdf/bookmark', 'pdf', 'm then a letter bookmarks the page', [key('m q'), settle, key('h'), settle, key('h'), settle, key('` q'), settle], all(becomes('app.marks.length', 1), becomes('app.pdf.page', 2))),
    flow('pdf/pages-quickly', 'pdf.top', 'l pressed three times quickly turns three pages', [key('l l l'), settle], becomes('app.pdf.page', 3)),
    flow('pdf/search', 'pdf.top', 'Space F searches the whole document', [key('Space F'), { waitFor: 'aside input' }, { type: 'Introduction' }, key('Enter'), { waitFor: 'aside .row' }, settle], grows('page.rows.panel')),
    flow('pdf/search-jump', 'pdf.top', 'Enter on a result goes to its page',
      [key('Space F'), { waitFor: 'aside input' }, { type: 'Introduction' }, key('Enter'), { waitFor: 'aside .row' }, settle, key('G'), settle, key('Enter'), settle], changes('app.pdf.page')),
    flow('pdf/stats', 'pdf', 'Space d shows the document’s statistics', [key('Space d'), settle], becomes('app.view', 'stats')),
    flow('pdf/copy-page', 'pdf.top', 'Space c copies the page’s text', [key('Space c'), settle], copied(/Comprehensive Document/)),
    flow('pdf/link-internal', 'pdf.links', 'a click on a link to a page goes there', [key('f'), settle, { click: { el: '.pdf .link', nth: 0 } }, settle],
      all(becomes('app.pdf.page', 2), becomes('app.jumps.back', true))),
    flow('pdf/link-back', 'pdf.links', 'Ctrl+o comes back from a link', [key('f'), settle, { click: { el: '.pdf .link', nth: 0 } }, settle, key('C-o'), settle], becomes('app.pdf.page', 0)),
    flow('pdf/link-external', 'pdf.links', 'a click on a link to the web opens the browser', [key('f'), settle, { click: { el: '.pdf .link', nth: 1 } }, settle],
      opened(/https:\/\/example\.com/)),
    flow('pdf/link-highlight', 'pdf.links', 'f shows where the links are', [key('f'), settle], changes('page.html')),
    flow('pdf/watch', 'pdf', 'Space w watches the file and says so', [key('Space w'), settle], all(becomes('app.pdf.watching', true), (b, a) => say('the status line should say so', a.page.status.some((s) => /watching file/.test(s))))),
    flow('pdf/visual-copy', 'pdf.normal', 'v, w, y copies from the cursor', [key('v w w'), settle, key('y'), settle], copied(/\w/)),
    flow('pdf/last-page', 'pdf', 'G goes to the last page', [key('G'), settle], becomes('app.pdf.page', 19)),
    flow('pdf/first-page', 'pdf', 'gg goes to the first page', [key('g g'), settle], becomes('app.pdf.page', 0)),
  ];
}

