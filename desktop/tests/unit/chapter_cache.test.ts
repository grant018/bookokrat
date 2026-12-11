import assert from 'node:assert/strict';
import test from 'node:test';
import type { Chapter } from '../../src/lib/api.ts';
import { ChapterCache } from '../../src/lib/chapter_cache.ts';

const mkChapter = (index: number): Chapter => ({
  index,
  title: `Ch ${index}`,
  parts: [0],
  blocks: [],
});

test('ChapterCache evicts least-recently-used chapters and promotes hits', async () => {
  const cache = new ChapterCache(2);
  let loads = 0;
  const loader = async (i: number) => {
    loads++;
    return mkChapter(i);
  };

  await cache.getOrLoad(0, loader);
  await cache.getOrLoad(1, loader);
  // Access chapter 0 again to promote it over chapter 1.
  await cache.getOrLoad(0, loader);
  assert.equal(loads, 2);

  // Loading chapter 2 evicts chapter 1, keeping 0 and 2.
  await cache.getOrLoad(2, loader);
  assert.equal(cache.has(0), true);
  assert.equal(cache.has(1), false);
  assert.equal(cache.has(2), true);
});

test('ChapterCache removes failed promises so retries succeed', async () => {
  const cache = new ChapterCache(2);
  await assert.rejects(() => cache.getOrLoad(0, () => Promise.reject(new Error('io'))));
  // Wait a microtask for rejection cleanup handler.
  await Promise.resolve();
  assert.equal(cache.has(0), false);
  const ok = await cache.getOrLoad(0, () => Promise.resolve(mkChapter(0)));
  assert.equal(ok.index, 0);
});
