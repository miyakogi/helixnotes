import assert from 'node:assert/strict';
import test from 'node:test';
import { effectiveTags, noteHasTag, sameTagSet } from './note-tags.ts';

test('effectiveTags combines frontmatter and inline tags without duplicates', () => {
  assert.deepEqual(effectiveTags(['work', 'shared'], ['shared', '日本語', 'work']), ['work', 'shared', '日本語']);
  assert.deepEqual(effectiveTags(undefined, ['inline']), ['inline']);
  assert.deepEqual(effectiveTags(['front'], undefined), ['front']);
  assert.deepEqual(effectiveTags([], []), []);
});

test('noteHasTag checks both frontmatter and inline tags', () => {
  const note = { meta: { tags: ['front'] }, inline_tags: ['inline', '日本語'] };
  assert.equal(noteHasTag(note, 'front'), true);
  assert.equal(noteHasTag(note, 'inline'), true);
  assert.equal(noteHasTag(note, '日本語'), true);
  assert.equal(noteHasTag(note, 'missing'), false);
  assert.equal(noteHasTag({ meta: { tags: [] } }, 'inline'), false);
});

test('sameTagSet ignores order but detects membership changes', () => {
  assert.equal(sameTagSet(['a', 'b'], ['b', 'a']), true);
  assert.equal(sameTagSet(['a', 'b'], ['a']), false);
  assert.equal(sameTagSet(['a'], ['b']), false);
  assert.equal(sameTagSet([], []), true);
});
