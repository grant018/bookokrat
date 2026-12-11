import assert from 'node:assert/strict';
import test from 'node:test';
import { Keymap, KeySequence, keyLabel } from '../../src/lib/keys.ts';

test('Keymap resolves single-key and multi-key chord bindings', () => {
  const map = new Keymap({
    global: [
      { keys: ['Space', 'f'], action: 'open_book_search' },
      { keys: ['Space', 'F'], action: 'open_book_search_fresh' },
      { keys: ['C-s'], action: 'open_settings' },
    ],
    content: [{ keys: ['g', 'g'], action: 'jump_to_top' }],
  });

  assert.deepEqual(map.lookup('global', ['Space']), { kind: 'prefix' });
  assert.deepEqual(map.lookup('global', ['Space', 'f']), { kind: 'found', action: 'open_book_search' });
  assert.deepEqual(map.lookup('global', ['Space', 'z']), { kind: 'none' });
  assert.deepEqual(map.lookup('content', ['g', 'g']), { kind: 'found', action: 'jump_to_top' });
  assert.deepEqual(map.keysFor('global', 'open_settings'), [['C-s']]);
});

test('KeySequence accumulates keys and clears cleanly', () => {
  const seen: string[][] = [];
  const seq = new KeySequence((keys) => seen.push(keys));
  seq.push('Space', true);
  assert.deepEqual(seq.keys, ['Space']);
  seq.push('f', true);
  assert.deepEqual(seq.keys, ['Space', 'f']);
  seq.clear();
  assert.deepEqual(seq.keys, []);
  assert.deepEqual(seen.at(-1), []);
});

test('keyLabel formats human-readable key caps', () => {
  assert.equal(keyLabel('C-o'), 'Ctrl+o');
  assert.equal(keyLabel('S-Tab'), 'Shift+Tab');
  assert.equal(keyLabel('Up'), '↑');
});
