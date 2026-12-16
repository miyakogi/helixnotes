import assert from 'node:assert/strict';
import test from 'node:test';
import { Schema } from '@tiptap/pm/model';

const {
  sortBacklinkNotes,
  visibleBacklinkMentions,
  hiddenBacklinkMentionCount,
  clampBacklinksWidth,
  resizeBacklinksWidth,
  backlinkMentionKey,
  pickBacklinkMatch,
  findSourceWikiLinkMatches,
  findSourceUnlinkedBacklinkMatches,
  findRichTextUnlinkedBacklinkMatches,
} = await import(new URL('./backlinks.ts', import.meta.url));
const { findSourceMatches } = await import(new URL('../editor/search.ts', import.meta.url));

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

test('finds unlinked mentions using exact body casing', () => {
  const text = 'Project Alpha mentions project alpha and PROJECT ALPHA.';
  const matches = findSourceMatches(text, 'Project Alpha', { matchCase: true, wholeWord: false });
  assert.deepEqual(matches.map((match) => text.slice(match.from, match.to)), ['Project Alpha']);
});

test('picks an unlinked mention by its surrounding context', () => {
  const text = 'Target first.\nMiddle line.\nTarget second.';
  const matches = findSourceMatches(text, 'Target', { matchCase: true, wholeWord: false });
  const candidates = matches.map((match) => ({
    ...match,
    beforeText: text.slice(Math.max(0, match.from - 80), match.from),
    afterText: text.slice(match.to, Math.min(text.length, match.to + 80)),
  }));
  assert.equal(pickBacklinkMatch(candidates, 'Middle line.\n', ' second.', 0)?.from, text.lastIndexOf('Target'));
});


test('filters source unlinked candidates like the backend', () => {
  const inline = '`Target`\n\nTarget';
  let matches = findSourceUnlinkedBacklinkMatches(inline, 'Target');
  assert.equal(matches.length, 1);
  assert.equal(inline.slice(matches[0].from, matches[0].to), 'Target');
  assert.ok(matches[0].from > inline.indexOf('`Target`'));

  const wiki = '[[Other|Target]]\n[[tag/Target]]\n\nTarget';
  matches = findSourceUnlinkedBacklinkMatches(wiki, 'Target');
  assert.equal(matches.length, 1);
  assert.ok(matches[0].from > wiki.indexOf('[[tag/Target]]'));

  const thematic = '---\n\nTarget\n\n---';
  matches = findSourceUnlinkedBacklinkMatches(thematic, 'Target');
  assert.equal(matches.length, 1);
  assert.equal(matches[0].from, thematic.indexOf('Target'));

  const fenced = '```\nTarget\n```\nTarget';
  matches = findSourceUnlinkedBacklinkMatches(fenced, 'Target');
  assert.equal(matches.length, 1);
  assert.equal(matches[0].from, fenced.lastIndexOf('Target'));
});

test('source unlinked candidates keep exact casing, boundaries and occurrence alignment', () => {
  const text = '`Target`\n\n[[Other|Target]]\n\nTarget first.\n\nTarget second.\n\nnotebook Target_';
  const matches = findSourceUnlinkedBacklinkMatches(text, 'Target');
  assert.deepEqual(matches.map((match) => text.slice(match.from, match.to)), ['Target', 'Target']);
  assert.equal(matches[0].from, text.indexOf('Target first.'));
  assert.equal(matches[1].from, text.indexOf('Target second.'));
  const candidates = matches.map((match) => ({
    ...match,
    beforeText: text.slice(Math.max(0, match.from - 80), match.from),
    afterText: text.slice(match.to, Math.min(text.length, match.to + 80)),
  }));
  const picked = pickBacklinkMatch(candidates, 'Target first.\n\n', ' second.\n\n', 0);
  assert.equal(picked?.from, matches[1].from);

  assert.deepEqual(findSourceUnlinkedBacklinkMatches('Target target TARGET', 'Target').length, 1);
  assert.equal(findSourceUnlinkedBacklinkMatches('Notebook\nNote here\nNote_2', 'Note').length, 1);
  const adjacent = 'Linux Kernelを使う。';
  assert.equal(findSourceUnlinkedBacklinkMatches(adjacent, 'Linux Kernel').length, 1);
});

test('source unlinked candidates reduce overlapping matches left to right', () => {
  const dotted = 'a.a.a';
  const dottedMatches = findSourceUnlinkedBacklinkMatches(dotted, 'a.a');
  assert.deepEqual(dottedMatches, [{ from: 0, to: 3 }]);
  const repeated = 'あああ';
  const repeatedMatches = findSourceUnlinkedBacklinkMatches(repeated, 'ああ');
  assert.deepEqual(repeatedMatches, [{ from: 0, to: 2 }]);
});

test('source unlinked candidates ignore unclosed fences and tag references', () => {
  const text = '~~~\nTarget\nstill code Target';
  assert.equal(findSourceUnlinkedBacklinkMatches(text, 'Target').length, 0);
  const tags = '[[tag/Target]] [[Target]] Target';
  const matches = findSourceUnlinkedBacklinkMatches(tags, 'Target');
  assert.equal(matches.length, 1);
  assert.equal(matches[0].from, tags.lastIndexOf('Target'));
});

const schema = new Schema({
  nodes: {
    doc: { content: 'block+' },
    paragraph: { group: 'block', content: 'inline*' },
    codeBlock: { group: 'block', content: 'text*', code: true },
    mathBlock: { group: 'block', content: 'text*' },
    text: { group: 'inline' },
  },
  marks: { code: {}, wikiLink: {}, bold: {} },
});
const p = (...children) => schema.node('paragraph', null, children);
const txt = (value, marks = []) => schema.text(value, marks.map((name) => schema.marks[name].create()));
const codeBlock = (value) => schema.node('codeBlock', null, value ? schema.text(value) : undefined);
const mathBlock = (value) => schema.node('mathBlock', null, value ? schema.text(value) : undefined);

test('rich text unlinked candidates exclude code blocks, math blocks, code marks and wiki-link marks', () => {
  const doc = schema.node('doc', null, [
    p(txt('Target', ['code'])),
    p(txt('Target', ['wikiLink'])),
    codeBlock('Target'),
    mathBlock('Target'),
    p(txt('plain Target here')),
  ]);
  const matches = findRichTextUnlinkedBacklinkMatches(doc, 'Target');
  assert.equal(matches.length, 1);
  assert.equal(doc.textBetween(matches[0].from, matches[0].to), 'Target');
  assert.equal(doc.resolve(matches[0].from).parent.textContent, 'plain Target here');
});

test('rich text unlinked candidates exclude raw wiki-link and tag-reference spans', () => {
  const doc = schema.node('doc', null, [
    p(txt('[[tag/Target]]')),
    p(txt('[[Other|Target]]')),
    p(txt('plain Target')),
  ]);
  const matches = findRichTextUnlinkedBacklinkMatches(doc, 'Target');
  assert.equal(matches.length, 1);
  assert.equal(doc.resolve(matches[0].from).parent.textContent, 'plain Target');
});

test('rich text unlinked candidates reduce overlapping matches left to right', () => {
  const doc = schema.node('doc', null, [p(txt('a.a.a'))]);
  const matches = findRichTextUnlinkedBacklinkMatches(doc, 'a.a');
  assert.equal(matches.length, 1);
  assert.equal(matches[0].from, 1);
  assert.equal(doc.textBetween(matches[0].from, matches[0].to), 'a.a');
});

test('rich text unlinked candidates keep mentions next to formatting delimiters', () => {
  const formatted = schema.node('doc', null, [p(txt('x'), txt('Target', ['bold']))]);
  const matches = findRichTextUnlinkedBacklinkMatches(formatted, 'Target');
  assert.equal(matches.length, 1);
  assert.equal(formatted.textBetween(matches[0].from, matches[0].to), 'Target');
  const plain = schema.node('doc', null, [p(txt('xTarget'))]);
  assert.equal(findRichTextUnlinkedBacklinkMatches(plain, 'Target').length, 0);
});

test('rich text unlinked candidates span ordinary marks but reject partial code marks', () => {
  const spanning = schema.node('doc', null, [
    p(txt('Tar', ['bold']), txt('get')),
  ]);
  let matches = findRichTextUnlinkedBacklinkMatches(spanning, 'Target');
  assert.equal(matches.length, 1);
  assert.equal(spanning.textBetween(matches[0].from, matches[0].to), 'Target');

  const partiallyCode = schema.node('doc', null, [
    p(txt('Tar'), txt('get', ['code'])),
  ]);
  assert.equal(findRichTextUnlinkedBacklinkMatches(partiallyCode, 'Target').length, 0);
});

test('rich text unlinked candidates enforce boundaries and occurrence alignment', () => {
  const doc = schema.node('doc', null, [
    p(txt('Target', ['wikiLink'])),
    p(txt('Target first.')),
    codeBlock('Target'),
    p(txt('Target second.')),
    p(txt('Notebook')),
    p(txt('Note here')),
    p(txt('Note_2')),
    p(txt('Linux Kernelを使う。')),
  ]);
  const matches = findRichTextUnlinkedBacklinkMatches(doc, 'Target');
  assert.equal(matches.length, 2);
  assert.equal(doc.resolve(matches[0].from).parent.textContent, 'Target first.');
  assert.equal(doc.resolve(matches[1].from).parent.textContent, 'Target second.');
  const candidates = matches.map((match) => ({
    ...match,
    beforeText: doc.textBetween(Math.max(0, match.from - 80), match.from, '\n'),
    afterText: doc.textBetween(match.to, Math.min(doc.content.size, match.to + 80), '\n'),
  }));
  assert.equal(pickBacklinkMatch(candidates, 'first.\n\n', ' second.', 0)?.from, matches[1].from);

  const noteMatches = findRichTextUnlinkedBacklinkMatches(doc, 'Note');
  assert.equal(noteMatches.length, 1);
  assert.equal(doc.resolve(noteMatches[0].from).parent.textContent, 'Note here');

  const kernelMatches = findRichTextUnlinkedBacklinkMatches(doc, 'Linux Kernel');
  assert.equal(kernelMatches.length, 1);
  assert.equal(doc.resolve(kernelMatches[0].from).parent.textContent, 'Linux Kernelを使う。');
});
