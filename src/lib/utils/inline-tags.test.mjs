import assert from 'node:assert/strict';
import test from 'node:test';
import {
  extractInlineTags,
  findInlineTags,
  formatCapacitiesTag,
  formatCreatedInlineTag,
  formatInlineTag,
  inlineTagPrefixAt,
  isSimpleInlineTagName,
  newInlineTagCandidate,
} from './inline-tags.ts';

test('extracts simple Latin and Japanese tags with Unicode boundaries', () => {
  const text = '#work and #日本語タグ、#仕事-2026 #parent/child　#全角スペース区切り';
  assert.deepEqual(extractInlineTags(text), [
    'work',
    '日本語タグ',
    '仕事-2026',
    'parent/child',
    '全角スペース区切り',
  ]);
});

test('simple tag boundaries follow tag characters, punctuation and Japanese adjacency', () => {
  assert.deepEqual(extractInlineTags('(#one) #two. #three、#four:'), ['one', 'two', 'three', 'four']);
  assert.deepEqual(extractInlineTags('「#日本語」と、#タグ'), ['日本語', 'タグ']);
  assert.deepEqual(extractInlineTags('日本語#glued foo#glued a_#glued C#tag'), []);
  assert.deepEqual(extractInlineTags('日本語 # spaced'), []);
  assert.deepEqual(extractInlineTags('#日本語タグです'), ['日本語タグです']);
});

test('bracketed tags allow spaces and support Japanese adjacency without altering internal whitespace', () => {
  assert.deepEqual(
    extractInlineTags('これは#[日本語 タグ]です。 #[  spaced\t tags  ] #[] #[   ]'),
    ['日本語 タグ', 'spaced\t tags']
  );
  assert.deepEqual(
    extractInlineTags('#[two  spaces] #[full　width]'),
    ['two  spaces', 'full　width']
  );
  assert.deepEqual(extractInlineTags('#[unterminated tag'), []);
  assert.deepEqual(extractInlineTags('#[first line\nsecond]'), []);
  assert.deepEqual(extractInlineTags('#[2026] #[_]'), ['2026', '_']);
});

test('legacy #[[spaced name]] tags parse as their inner tag without stray brackets', () => {
  assert.deepEqual(
    extractInlineTags('#[[Linux Kernel]] and #[[CPU Scheduler]] #[[dotfiles]]'),
    ['Linux Kernel', 'CPU Scheduler', 'dotfiles']
  );
  assert.deepEqual(
    findInlineTags('x #[[Linux Kernel]] y').map((m) => [m.tag, m.from, m.to]),
    [['Linux Kernel', 2, 2 + '#[[Linux Kernel]]'.length]]
  );
  assert.deepEqual(extractInlineTags('#[[unclosed [Linux]'), []);
});

test('Capacities-style [[tag/...]] references parse as inline tags and stay distinct from wiki links', () => {
  assert.deepEqual(
    extractInlineTags('[[tag/Linux Kernel]] and [[tag/CPU Scheduler]] with [[Wiki Link]] [[Note#heading]]'),
    ['Linux Kernel', 'CPU Scheduler']
  );
  assert.deepEqual(extractInlineTags('`[[tag/code]]` [[tag/real]] ![[tag/embed]]'), ['real']);
  assert.deepEqual(extractInlineTags('[[tag/unclosed'), []);
  assert.deepEqual(
    findInlineTags('x [[tag/Linux Kernel]] y').map((m) => [m.tag, m.from, m.to]),
    [['Linux Kernel', 2, 2 + '[[tag/Linux Kernel]]'.length]]
  );
});

test('tag names preserve case and deduplicate in order', () => {
  assert.deepEqual(extractInlineTags('#Work #a #WORK #a'), ['Work', 'a', 'WORK']);
  assert.deepEqual(extractInlineTags('#[Mixed   Case] #[mixed case]'), ['Mixed   Case', 'mixed case']);
  assert.deepEqual(extractInlineTags('#123 #2026goals'), ['2026goals']);
});

test('headings, fenced code, inline code, URLs, wiki links, HTML and escapes are ignored', () => {
  const text = [
    '# Heading',
    '## Title #heading-tag',
    '```md',
    '# fenced-tag',
    '```',
    '~~~',
    '# tilde-tag',
    '~~~',
    '`#inline-tag` and ``#double-code`` after #real',
    'https://example.com/?q=#url-tag www.example.com/#www-tag <https://x.test/?q=#auto-tag>',
    '[[Note#heading]] [[#wiki-tag]]',
    '<span style="color:#style-tag">x</span> <!-- #comment-tag -->',
    '\\#escaped-tag and \\\\#after-backslash',
  ].join('\n');
  assert.deepEqual(extractInlineTags(text), ['heading-tag', 'real', 'after-backslash']);
});

test('multiline HTML comments hide tags until the comment closes', () => {
  assert.deepEqual(extractInlineTags('<!-- hidden\n#inside\n-->\n#shown'), ['shown']);
});

test('findInlineTags reports source spans for simple and bracketed tags', () => {
  const text = 'x #a #[b c] y #日本語';
  assert.deepEqual(findInlineTags(text), [
    { from: 2, to: 4, tag: 'a', bracketed: false },
    { from: 5, to: 11, tag: 'b c', bracketed: true },
    { from: 14, to: 18, tag: '日本語', bracketed: false },
  ]);
});

test('formatInlineTag chooses a simple or bracketed form and rejects unrepresentable names', () => {
  assert.equal(isSimpleInlineTagName('work'), true);
  assert.equal(isSimpleInlineTagName('日本語'), true);
  assert.equal(isSimpleInlineTagName('spaced tag'), false);
  assert.equal(isSimpleInlineTagName('123'), false);
  assert.equal(isSimpleInlineTagName('a]b'), false);
  assert.equal(formatInlineTag('work'), '#work');
  assert.equal(formatInlineTag('日本語'), '#日本語');
  assert.equal(formatInlineTag('spaced tag'), '#[spaced tag]');
  assert.equal(formatCapacitiesTag('spaced tag'), '[[tag/spaced tag]]');
  assert.equal(formatCapacitiesTag('Linux Kernel'), '[[tag/Linux Kernel]]');
  assert.equal(formatCapacitiesTag(''), null);
  assert.equal(formatCapacitiesTag('a]b'), null);
  assert.equal(formatInlineTag('_'), '#[_]');
  assert.equal(formatInlineTag(''), null);
  assert.equal(formatInlineTag('a]b'), null);
  assert.equal(formatInlineTag('a\nb'), null);
});

test('new tag candidates accept typed words not already used by an existing tag', () => {
  const tags = [['helixnotes', 4], ['spaced tag', 2], ['Mixed Case', 1]];
  assert.equal(newInlineTagCandidate(tags, 'helix', false, false), 'helix');
  assert.equal(formatCreatedInlineTag('helix', false, false), '#helix');
  assert.equal(formatCreatedInlineTag('helix', true, false), '#[helix]');
  assert.equal(formatCreatedInlineTag('my tag', false, false), '#[my tag]');
  assert.equal(formatCreatedInlineTag('helix', true, true), '[[tag/helix]]');
  assert.equal(newInlineTagCandidate(tags, 'helixnotes', false, false), null);
  assert.equal(newInlineTagCandidate(tags, 'helixnotes', true, false), null);
  assert.equal(newInlineTagCandidate(tags, '', false, false), null);
  assert.equal(newInlineTagCandidate(tags, '   ', true, false), null);
  assert.equal(newInlineTagCandidate(tags, 'spaced tag', false, false), null);
  assert.equal(newInlineTagCandidate(tags, 'a]b', true, true), null);
});

test('inlineTagPrefixAt finds the typed tag query at the caret', () => {
  assert.deepEqual(inlineTagPrefixAt('hello #wor'), { from: 6, query: 'wor', bracketed: false });
  assert.deepEqual(inlineTagPrefixAt('#日本語'), { from: 0, query: '日本語', bracketed: false });
  assert.deepEqual(inlineTagPrefixAt('#'), { from: 0, query: '', bracketed: false });
  assert.deepEqual(inlineTagPrefixAt('hello #[spaced t'), { from: 6, query: 'spaced t', bracketed: true });
  assert.deepEqual(inlineTagPrefixAt('これは#[日本 語'), { from: 3, query: '日本 語', bracketed: true });
  assert.deepEqual(inlineTagPrefixAt('hello [[tag/Lin'), { from: 6, query: 'Lin', bracketed: true, capacities: true });
  assert.deepEqual(inlineTagPrefixAt('[[tag/'), { from: 0, query: '', bracketed: true, capacities: true });
  assert.equal(inlineTagPrefixAt('hello [[Lin'), null);
  assert.equal(inlineTagPrefixAt('#[[tag/Lin')?.capacities, undefined);
  assert.equal(inlineTagPrefixAt('foo#bar'), null);
  assert.equal(inlineTagPrefixAt('\\#bar'), null);
  assert.equal(inlineTagPrefixAt('## heading'), null);
  assert.equal(inlineTagPrefixAt('# '), null);
  assert.equal(inlineTagPrefixAt('#[done]'), null);
  assert.equal(inlineTagPrefixAt('plain text'), null);
});
