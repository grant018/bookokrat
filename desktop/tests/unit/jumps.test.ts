import assert from 'node:assert/strict';
import test from 'node:test';
import { JumpList, type JumpLocation } from '../../src/lib/jumps.ts';

const loc = (chapter: number, node: number): JumpLocation => ({
  chapter,
  node,
  offset: 0,
  scrollTop: node * 20,
  layout: '800',
  cursor: null,
});

test('JumpList tracks back/forward navigation and enforces capacity', () => {
  const jumps = new JumpList(3);
  jumps.push(loc(0, 1));
  jumps.push(loc(0, 1)); // duplicate adjacent entry ignored
  jumps.push(loc(1, 5));
  jumps.push(loc(2, 9));
  jumps.push(loc(3, 12)); // evicts oldest (0, 1)

  assert.equal(jumps.canGoBack(loc(4, 0)), true);
  assert.deepEqual(jumps.back(loc(4, 0))?.chapter, 3);
  assert.deepEqual(jumps.back(loc(3, 12))?.chapter, 2);
  assert.equal(jumps.canGoForward, true);
  assert.deepEqual(jumps.forward()?.chapter, 3);
  assert.deepEqual(jumps.forward()?.chapter, 4);
  assert.equal(jumps.canGoForward, false);
});
