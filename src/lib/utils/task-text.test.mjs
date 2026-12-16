import assert from 'node:assert/strict';
import test from 'node:test';
import { taskTextParts } from './task-text.ts';

const plain = (text) => ({ text, link: false });
const link = (text) => ({ text, link: true });

test('wiki-links show their alias, or the note name when there is none', () => {
  assert.deepEqual(taskTextParts('[[Shopping list|Buy]] gift for my [[Alex|brother]]'), [
    link('Buy'), plain(' gift for my '), link('brother'),
  ]);
  assert.deepEqual(taskTextParts('Task with link to [[Second note]]'), [plain('Task with link to '), link('Second note')]);
  assert.deepEqual(taskTextParts('[[Note|]]'), [link('Note')]);
});

test('text without a complete wiki-link is left as written', () => {
  for (const text of ['Plain task', 'open [[ only', 'empty [[]] link', 'a [link](url) b', 'x [[a]b]] y']) {
    assert.deepEqual(taskTextParts(text), [plain(text)]);
  }
  assert.deepEqual(taskTextParts(''), []);
});

test('a stray opening does not swallow a later link', () => {
  assert.deepEqual(taskTextParts('[[ [[Note]]'), [plain('[[ '), link('Note')]);
  assert.deepEqual(taskTextParts('[[tag/Linux Kernel]]'), [plain('[[tag/Linux Kernel]]')]);
});
