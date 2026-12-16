import assert from 'node:assert/strict';
import test from 'node:test';

const {
  sortBacklinkNotes,
  visibleBacklinkMentions,
  hiddenBacklinkMentionCount,
  clampBacklinksWidth,
  resizeBacklinksWidth,
  backlinkMentionKey,
  pickBacklinkMatch,
  findSourceWikiLinkMatches,
} = await import(new URL('./backlinks.ts', import.meta.url));

const mention = (line) => ({
  line,
  before: 'before ',
  link_text: 'Target',
  after: ' after',
  occurrence: line - 1,
});

test('sorts notes by title case-insensitively, then path', () => {
  const notes = [
    { source_path: 'z.md', source_title: 'Zeta', mentions: [] },
    { source_path: 'b.md', source_title: 'alpha', mentions: [] },
    { source_path: 'a.md', source_title: 'Alpha', mentions: [] },
  ];
  assert.deepEqual(sortBacklinkNotes(notes).map((n) => n.source_path), ['a.md', 'b.md', 'z.md']);
});

test('shows three mentions by default and all when expanded', () => {
  const note = { source_path: 'a.md', source_title: 'A', mentions: [1, 2, 3, 4, 5].map(mention) };
  assert.deepEqual(visibleBacklinkMentions(note, false).map((m) => m.line), [1, 2, 3]);
  assert.deepEqual(visibleBacklinkMentions(note, true).map((m) => m.line), [1, 2, 3, 4, 5]);
  assert.equal(hiddenBacklinkMentionCount(note), 2);
});

test('clamps the backlinks width to 240..600', () => {
  assert.equal(clampBacklinksWidth(100), 240);
  assert.equal(clampBacklinksWidth(300), 300);
  assert.equal(clampBacklinksWidth(900), 600);
});

test('dragging the left edge left widens the panel', () => {
  assert.equal(resizeBacklinksWidth(300, -50), 350);
  assert.equal(resizeBacklinksWidth(300, 50), 250);
  assert.equal(resizeBacklinksWidth(590, -50), 600);
  assert.equal(resizeBacklinksWidth(250, 50), 240);
});

test('builds a stable mention key', () => {
  const note = { source_path: 'a.md', source_title: 'A', mentions: [] };
  assert.equal(backlinkMentionKey(note, mention(7)), 'a.md:7');
});

test('picks the match whose surrounding context fits best', () => {
  const candidates = [
    { from: 1, to: 2, beforeText: 'first alpha', afterText: 'omega end' },
    { from: 3, to: 4, beforeText: 'see the', afterText: 'here now' },
  ];
  assert.equal(pickBacklinkMatch(candidates, 'please see the', 'here now')?.from, 3);
  assert.equal(pickBacklinkMatch(candidates, 'unrelated', 'unrelated')?.from, 1);
});

test('picks the second same link when its context follows the first mention', () => {
  const candidates = [
    { from: 1, to: 2, beforeText: '\n', afterText: ' first occurrence.\nmiddle line.' },
    { from: 3, to: 4, beforeText: 'same first occurrence.\nmiddle line.\n', afterText: ' second occurrence.\n' },
  ];
  assert.equal(pickBacklinkMatch(candidates, 'middle line.\n', ' second occurrence.\n')?.from, 3);
});

test('finds only wiki-link matches in source text', () => {
  const text = 'same [[Target|same]] plain same [[Other|same]] [[Target|same]]';
  const matches = findSourceWikiLinkMatches(text, 'same');
  assert.equal(matches.length, 3);
  assert.equal(text.slice(matches[0].from, matches[0].to), 'same');
  assert.equal(text.slice(matches[2].from, matches[2].to), 'same');
});

test('ignores Capacities tag references when finding backlink links', () => {
  assert.deepEqual(findSourceWikiLinkMatches('[[tag/Linux Kernel]] and [[Linux Kernel]]', 'tag/Linux Kernel'), []);
  assert.equal(findSourceWikiLinkMatches('[[tag/Linux Kernel]] and [[Linux Kernel]]', 'Linux Kernel').length, 1);
});

test('breaks a context tie with the occurrence index', () => {
  const candidates = [
    { from: 1, to: 2, beforeText: 'same', afterText: 'context' },
    { from: 3, to: 4, beforeText: 'same', afterText: 'context' },
  ];
  assert.equal(pickBacklinkMatch(candidates, 'same', 'context', 1)?.from, 3);
});
