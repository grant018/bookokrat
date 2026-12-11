import assert from 'node:assert/strict';
import test from 'node:test';
import { BUILTIN_THEMES, customTheme, findTheme, pageColors, roles } from '../../src/lib/themes.ts';

test('customTheme accepts both lowercase and uppercase 6-digit hex and rejects malformed colors', () => {
  const upper = Array(16).fill('#AABBCC');
  upper[0] = '#101010';
  upper[5] = '#EFEFEF';
  const parsed = customTheme('My Theme', upper);
  assert.ok(parsed);
  assert.equal(parsed.colors[0], '#101010');
  assert.equal(parsed.colors[1], '#aabbcc');

  assert.equal(customTheme('Short', ['#111111']), null);
  assert.equal(customTheme('BadHex', Array(16).fill('#zzzzzz')), null);
});

test('findTheme resolves terminal theme aliases', () => {
  assert.equal(findTheme(BUILTIN_THEMES, 'Kanagawa')?.name, 'Kanagawa Wave');
  assert.equal(findTheme(BUILTIN_THEMES, 'Rosepine Moon')?.name, 'Rosé Pine Moon');
});

test('roles and pageColors derive valid hex colors for all built-in themes', () => {
  for (const t of BUILTIN_THEMES) {
    const r = roles(t);
    assert.match(r.page, /^#[0-9a-f]{6}$/);
    assert.match(r.text, /^#[0-9a-f]{6}$/);
    assert.match(r.accent, /^#[0-9a-f]{6}$/);
    const pc = pageColors(t);
    assert.ok(Number.isInteger(pc.paper) && pc.paper >= 0 && pc.paper <= 0xffffff);
    assert.ok(Number.isInteger(pc.ink) && pc.ink >= 0 && pc.ink <= 0xffffff);
  }
});
