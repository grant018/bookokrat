// What every case of the action tests starts from: a book made for the
// purpose, a small library around it, and folders of settings and state
// that are nobody's real ones.

import { copyFileSync, existsSync, mkdirSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { crc32, deflateRawSync } from 'node:zlib';

/** The books and documents of the test library, by the names cases use. */
export const BOOKS = {
  /** Made by `companion()`: links, notes, a picture, a nested contents list. */
  epub: 'companion.epub',
  /** Other books on the shelf. */
  second: 'digital_frontier.epub',
  third: 'test_book_7_chapters.epub',
  /** A typeset document with its SyncTeX data. */
  pdf: 'test_comprehensive.pdf',
  /** Four pages with links between them and to the web. */
  links: 'vhs_links.pdf',
};

/** Words placed in the made book for cases to find, select and follow. */
export const TEXT = {
  /** In chapter 1 three times, in chapter 3 twice, nowhere else. */
  rare: 'zebrafish',
  /** A run of words in the second paragraph of chapter 1. */
  phrase: 'lantern keeper',
  /** A run of words in the fifth paragraph of chapter 1. */
  other: 'harbour bell',
  /** A run of words on the first page of the PDF. */
  pdfPhrase: 'Comprehensive Document',
};

function zip(files) {
  const parts = [];
  const directory = [];
  let offset = 0;
  for (const { name, data, store } of files) {
    const raw = Buffer.from(data);
    const body = store ? raw : deflateRawSync(raw);
    const named = Buffer.from(name);
    const sizes = Buffer.alloc(12);
    sizes.writeUInt32LE(crc32(raw), 0);
    sizes.writeUInt32LE(body.length, 4);
    sizes.writeUInt32LE(raw.length, 8);
    const method = store ? 0 : 8;
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(method, 8);
    sizes.copy(local, 14);
    local.writeUInt16LE(named.length, 26);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(method, 10);
    sizes.copy(central, 16);
    central.writeUInt16LE(named.length, 28);
    central.writeUInt32LE(offset, 42);
    parts.push(local, named, body);
    directory.push(central, named);
    offset += local.length + named.length + body.length;
  }
  const listed = Buffer.concat(directory);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(files.length, 8);
  end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(listed.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, listed, end]);
}

const FILLER = [
  'The road ran on past the mill and over the low bridge, where the water was slow and brown.',
  'Nobody in the village could say who had built the tower, or what it had been for.',
  'She counted the steps as she climbed, and lost the count somewhere past two hundred.',
  'By evening the wind had turned, and with it came the smell of rain from the hills.',
  'He kept the letters in a tin box under the stairs, and read none of them twice.',
];

/** `count` paragraphs for chapter `chapter`, each opening with a tag such
    as C2P07 that is nowhere else in the book. */
function paragraphs(chapter, count, extra = {}) {
  const out = [];
  for (let n = 1; n <= count; n++) {
    const tag = `C${chapter}P${String(n).padStart(2, '0')}`;
    const filler = [0, 1, 2].map((k) => FILLER[(n + k + chapter) % FILLER.length]).join(' ');
    out.push(`<p id="${tag.toLowerCase()}">${tag} ${extra[n] ?? ''} ${filler}</p>`);
  }
  return out;
}

function page(title, body) {
  return `<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" lang="en">
<head><title>${title}</title></head>
<body>
${body}
</body>
</html>
`;
}

/** The book the cases read: four chapters with everything a reader can
    act on in a book. */
function companion() {
  const one = paragraphs(1, 36, {
    2: `The ${TEXT.phrase} saw a ${TEXT.rare} in the tide pool.`,
    3: 'A link <a id="within" href="#c1p30">further down this chapter</a>, one to <a id="across" href="chapter2.xhtml#second-two">a section of the next chapter</a>, and one to <a id="outside" href="https://example.com/companion">the web</a>.',
    4: 'This sentence has a note<a id="noteref" epub:type="noteref" href="#fn1">1</a> attached to it.',
    5: `The ${TEXT.other} rang twice for the ${TEXT.rare}.`,
    20: `A third ${TEXT.rare} was never found.`,
  });
  one.splice(6, 0, '<p><img src="images/diagram.svg" alt="A diagram of the harbour"/></p>');
  one.splice(18, 0, '<h2 id="first-two">The Harbour</h2>');
  one.splice(10, 0, '<h2 id="first-one">The Tide Pool</h2>');
  const two = paragraphs(2, 40);
  two.splice(
    30,
    0,
    '<pre><code class="language-python">def keeper(lantern):\n    return lantern.lit()\n</code></pre>',
    '<table><tr><th>Tide</th><th>Hour</th></tr><tr><td>High</td><td>Six</td></tr><tr><td>Low</td><td>Noon</td></tr></table>',
  );
  two.splice(20, 0, '<h2 id="second-two">The Second Section</h2>', '<ul><li>First item of the list</li><li>Second item of the list</li></ul>');
  two.splice(8, 0, '<h2 id="second-one">The First Section</h2>');
  const three = paragraphs(3, 60, {
    10: `Here the ${TEXT.rare} returns.`,
    45: `And the last ${TEXT.rare} of the book.`,
  });
  const four = paragraphs(4, 2);

  const chapters = [
    ['chapter1.xhtml', 'The Tide', `<h1>The Tide</h1>\n${one.join('\n')}\n<aside epub:type="footnote" id="fn1"><p>The note itself: tides are counted from the new moon.</p></aside>`],
    ['chapter2.xhtml', 'The Tower', `<h1>The Tower</h1>\n${two.join('\n')}`],
    ['chapter3.xhtml', 'The Long Road', `<h1>The Long Road</h1>\n${three.join('\n')}`],
    ['chapter4.xhtml', 'The End', `<h1>The End</h1>\n${four.join('\n')}`],
  ];
  const nav = page(
    'Contents',
    `<nav epub:type="toc"><ol>
<li><a href="chapter1.xhtml">The Tide</a><ol>
  <li><a href="chapter1.xhtml#first-one">The Tide Pool</a></li>
  <li><a href="chapter1.xhtml#first-two">The Harbour</a></li>
</ol></li>
<li><a href="chapter2.xhtml">The Tower</a><ol>
  <li><a href="chapter2.xhtml#second-one">The First Section</a></li>
  <li><a href="chapter2.xhtml#second-two">The Second Section</a></li>
</ol></li>
<li><a href="chapter3.xhtml">The Long Road</a></li>
<li><a href="chapter4.xhtml">The End</a></li>
</ol></nav>`,
  );
  const opf = `<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:identifier id="id">bookokrat-action-tests</dc:identifier>
  <dc:title>The Reader's Companion</dc:title>
  <dc:creator>A. Tester</dc:creator>
  <dc:language>en</dc:language>
  <meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>
</metadata>
<manifest>
  <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
  <item id="diagram" href="images/diagram.svg" media-type="image/svg+xml"/>
${chapters.map(([file], i) => `  <item id="c${i + 1}" href="${file}" media-type="application/xhtml+xml"/>`).join('\n')}
</manifest>
<spine>
${chapters.map((_, i) => `  <itemref idref="c${i + 1}"/>`).join('\n')}
</spine>
</package>
`;
  const svg =
    '<svg xmlns="http://www.w3.org/2000/svg" width="480" height="240" viewBox="0 0 480 240"><rect width="480" height="240" fill="#345"/><circle cx="240" cy="120" r="80" fill="#fc6"/></svg>';
  return zip([
    { name: 'mimetype', data: 'application/epub+zip', store: true },
    {
      name: 'META-INF/container.xml',
      data: '<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>',
    },
    { name: 'OEBPS/content.opf', data: opf },
    { name: 'OEBPS/nav.xhtml', data: nav },
    { name: 'OEBPS/images/diagram.svg', data: svg },
    ...chapters.map(([file, title, body]) => ({ name: `OEBPS/${file}`, data: page(title, body) })),
  ]);
}

const CONFIG = `# Settings for the action tests. The look-up targets only print.
lookups:
  Echo:
    command: "printf 'Looked up: %s' {}"
    display: popup
  Lines:
    command: "seq 1 300 #"
    display: popup
  Away:
    command: "true"
    display: fire_and_forget
custom_themes:
  - scheme: "Test Tide"
    base00: "0B1D26"
    base01: "12303D"
    base02: "1B4558"
    base03: "5F7F8C"
    base04: "9DB6BF"
    base05: "D5E3E8"
    base06: "E6EFF2"
    base07: "F4F9FA"
    base08: "E06C75"
    base09: "E5A66B"
    base0A: "E5C07B"
    base0B: "98C379"
    base0C: "56B6C2"
    base0D: "61AFEF"
    base0E: "C678DD"
    base0F: "BE8A6A"
`;

/** Makes a fresh set of folders under `dir` for one run of the reader and
    returns the environment to start it with and where things are. */
export function makeWorld(dir, repo) {
  const at = (...parts) => join(dir, ...parts);
  for (const name of ['config/bookokrat', 'state', 'data', 'cache', 'library', 'spare', 'run']) {
    mkdirSync(at(name), { recursive: true });
  }
  writeFileSync(at('config/bookokrat/config.yaml'), CONFIG);
  // The desktop's own settings for fonts and scale, so the page is laid
  // out as it is for the person at this machine.
  for (const name of ['dconf', 'gtk-3.0', 'fontconfig']) {
    const real = join(homedir(), '.config', name);
    if (existsSync(real)) symlinkSync(real, at('config', name));
  }
  const data = join(repo, 'tests/testdata');
  writeFileSync(at('library', BOOKS.epub), companion());
  copyFileSync(join(data, BOOKS.second), at('library', BOOKS.second));
  copyFileSync(join(data, BOOKS.third), at('library', BOOKS.third));
  copyFileSync(join(data, 'synctex', BOOKS.pdf), at('library', BOOKS.pdf));
  copyFileSync(join(data, 'synctex', 'test_comprehensive.synctex.gz'), at('library', 'test_comprehensive.synctex.gz'));
  copyFileSync(join(data, 'synctex', 'test_comprehensive.tex'), at('library', 'test_comprehensive.tex'));
  copyFileSync(join(data, BOOKS.links), at('library', BOOKS.links));
  // A folder outside the library, to add to it.
  copyFileSync(join(data, 'vhs_twocol.pdf'), at('spare', 'vhs_twocol.pdf'));
  writeFileSync(at('spare', 'notes.txt'), 'Not a book.\n');
  // Outside both: a file with a book's name that is not one, and a web page.
  mkdirSync(at('odd'));
  writeFileSync(at('odd', 'broken.epub'), 'This is not a zip file.\n');
  writeFileSync(
    at('odd', 'page.html'),
    `<html><head><title>A Single Page</title></head><body><h1>A Single Page</h1>${paragraphs(9, 30).join('\n')}</body></html>`,
  );
  return {
    dir,
    library: at('library'),
    spare: at('spare'),
    odd: at('odd'),
    run: at('run'),
    script: at('run', 'steps.json'),
    log: at('state', 'bookokrat', 'reader.log'),
    book: (name) => at('library', BOOKS[name] ?? name),
    env: {
      XDG_CONFIG_HOME: at('config'),
      XDG_STATE_HOME: at('state'),
      XDG_DATA_HOME: at('data'),
      XDG_CACHE_HOME: at('cache'),
      BOOKOKRAT_READER_SCRIPT: at('run', 'steps.json'),
      // Held at one size, so readers running side by side do not reflow
      // one another's pages.
      BOOKOKRAT_READER_WINDOW: '1360x860',
    },
  };
}
