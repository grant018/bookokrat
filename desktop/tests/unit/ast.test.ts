import assert from 'node:assert/strict';
import test from 'node:test';
import type { Node } from '../../src/lib/api.ts';
import { countWords, inlineWords } from '../../src/lib/ast.ts';

test('inlineWords counts nested text and link children', () => {
  assert.equal(
    inlineWords([
      { t: 'text', s: 'Hello world' },
      { t: 'link', kind: 'external', url: 'https://example.com', children: [{ t: 'text', s: 'three more words' }] },
    ]),
    5,
  );
});

test('countWords traverses all EPUB AST block types', () => {
  const nodes: Node[] = [
    { t: 'h', level: 1, text: [{ t: 'text', s: 'Chapter One' }] },
    { t: 'p', text: [{ t: 'text', s: 'Four words right here.' }] },
    { t: 'code', code: 'let x = 1;' },
    { t: 'quote', blocks: [{ t: 'p', text: [{ t: 'text', s: 'Quoted text' }] }] },
    { t: 'list', ordered: false, items: [{ blocks: [{ t: 'p', text: [{ t: 'text', s: 'List item' }] }] }] },
    {
      t: 'dl',
      items: [{ term: [{ t: 'text', s: 'Term' }], defs: [[{ t: 'p', text: [{ t: 'text', s: 'Definition body' }] }]] }],
    },
    {
      t: 'table',
      align: ['left'],
      header: [{ text: [{ t: 'text', s: 'Col' }] }],
      rows: [[{ text: [{ t: 'text', s: 'Val one' }] }]],
    },
  ];
  // 2 + 4 + 4 + 2 + 2 + 1 + 2 + 1 + 2 = 20
  assert.equal(countWords(nodes), 20);
});
