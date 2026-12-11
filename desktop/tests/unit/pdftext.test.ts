import assert from 'node:assert/strict';
import test from 'node:test';
import type { PdfLayer } from '../../src/lib/api.ts';
import { blockAt, boxes, findInLayer, foldQuery, nearest, textOf, wordAt } from '../../src/lib/pdftext.ts';

const sampleLayer: PdfLayer = {
  page: 2,
  links: [],
  lines: [
    {
      x0: 0.1,
      y0: 0.1,
      x1: 0.5,
      y1: 0.14,
      block: 0,
      text: 'Hello, “world” —',
      xs: Array.from({ length: 16 }, (_, i) => 0.1 + i * 0.025),
    },
    {
      x0: 0.1,
      y0: 0.15,
      x1: 0.5,
      y1: 0.19,
      block: 0,
      text: 'cooper-',
      xs: Array.from({ length: 7 }, (_, i) => 0.1 + i * 0.025),
    },
    {
      x0: 0.1,
      y0: 0.2,
      x1: 0.5,
      y1: 0.24,
      block: 0,
      text: 'ation across blocks',
      xs: Array.from({ length: 19 }, (_, i) => 0.1 + i * 0.02),
    },
    {
      x0: 0.1,
      y0: 0.3,
      x1: 0.5,
      y1: 0.34,
      block: 1,
      text: 'next block text',
      xs: Array.from({ length: 15 }, (_, i) => 0.1 + i * 0.02),
    },
  ],
};

test('foldQuery normalizes typographic quotes, dashes, case, and whitespace', () => {
  assert.equal(foldQuery('  “Hello”—‘World’\t\n '), '"hello"-\'world\'');
});

test('findInLayer finds case-insensitive, quote-folded, and cross-block matches without DOM', () => {
  const quoteHits = findInLayer(sampleLayer, '"world" -');
  assert.equal(quoteHits.length, 1);
  assert.equal(quoteHits[0]!.from.page, 2);
  assert.equal(quoteHits[0]!.from.l, 0);

  const crossBlock = findInLayer(sampleLayer, 'blocks next');
  assert.equal(crossBlock.length, 1);
  assert.equal(crossBlock[0]!.from.l, 2);
  assert.equal(crossBlock[0]!.to.l, 3);
});

test('nearest and boxes handle RTL lines with descending x positions safely', () => {
  const rtlLayer: PdfLayer = {
    page: 0,
    links: [],
    lines: [
      {
        x0: 0.2,
        y0: 0.1,
        x1: 0.8,
        y1: 0.15,
        block: 0,
        text: 'שלום',
        // Descending x coordinates typical of RTL PDF lines.
        xs: [0.75, 0.6, 0.45, 0.3],
      },
    ],
  };

  const caretRight = nearest(rtlLayer, 0, 0.72, 0.12);
  assert.deepEqual(caretRight, { page: 0, l: 0, c: 0 });

  const caretLeft = nearest(rtlLayer, 0, 0.25, 0.12);
  assert.deepEqual(caretLeft, { page: 0, l: 0, c: 3 });

  const rects = boxes({ from: { page: 0, l: 0, c: 0 }, to: { page: 0, l: 0, c: 2 } }, rtlLayer);
  assert.equal(rects.length, 1);
  assert.ok(rects[0]![2] > rects[0]![0], 'RTL box width must be positive');
});

test('textOf rejoins hyphenated line breaks and separates blocks with newlines', () => {
  const text = textOf({ from: { page: 2, l: 1, c: 0 }, to: { page: 2, l: 3, c: 14 } }, sampleLayer);
  assert.equal(text, 'cooperation across blocks\nnext block text');
});

test('wordAt and blockAt select whole word and paragraph boundaries', () => {
  const w = wordAt(sampleLayer, { page: 2, l: 2, c: 10 });
  assert.equal(textOf(w, sampleLayer), 'across');
  const b = blockAt(sampleLayer, { page: 2, l: 1, c: 0 });
  assert.equal(b.from.l, 0);
  assert.equal(b.to.l, 2);
});
