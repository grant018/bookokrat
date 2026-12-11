import assert from 'node:assert/strict';
import test from 'node:test';
import { fileName, isInsideFolder, parentTail } from '../../src/lib/paths.ts';

test('fileName handles POSIX and Windows paths and trailing separators', () => {
  assert.equal(fileName('/home/user/books/dune.epub'), 'dune.epub');
  assert.equal(fileName('/home/user/books/'), 'books');
  assert.equal(fileName('C:\\Users\\Reader\\Books\\dune.epub'), 'dune.epub');
  assert.equal(fileName('C:\\Users\\Reader\\Books\\'), 'Books');
  assert.equal(fileName('plain.pdf'), 'plain.pdf');
});

test('parentTail extracts trailing parent folders cross-platform', () => {
  assert.equal(parentTail('/a/b/c/d/book.epub', 2), 'c/d');
  assert.equal(parentTail('C:\\Users\\Reader\\Books\\SciFi\\dune.epub', 2), 'Books/SciFi');
  assert.equal(parentTail('/book.epub', 2), '');
});

test('isInsideFolder matches across POSIX and Windows separators without substring bugs', () => {
  assert.equal(isInsideFolder('/books/scifi/dune.epub', '/books'), true);
  assert.equal(isInsideFolder('/books/scifi/dune.epub', '/books/'), true);
  assert.equal(isInsideFolder('C:\\Books\\SciFi\\dune.epub', 'C:\\Books'), true);
  assert.equal(isInsideFolder('/books-extra/dune.epub', '/books'), false);
});
