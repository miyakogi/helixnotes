import assert from 'node:assert/strict';
import test from 'node:test';
import { EditorState } from '@codemirror/state';
import { markdown } from '@codemirror/lang-markdown';
import { ensureSyntaxTree } from '@codemirror/language';
import {
  inlineTagCompletionOptions,
  inlineTagCompletionResult,
  sourceInlineTagSpans,
} from '../src/lib/editor/source/inline-tags.ts';

function state(text) {
  const caret = text.indexOf('§');
  const doc = text.replace('§', '');
  const s = EditorState.create({ doc, selection: { anchor: caret >= 0 ? caret : 0 }, extensions: [markdown()] });
  ensureSyntaxTree(s, s.doc.length, 5000);
  return s;
}

test('source tag spans skip code blocks, inline code, URLs and HTML while preserving offsets', () => {
  const raw = [
    'Body #one and `#inline-code` and https://example.com/?q=#url and #日本語',
    '',
    '```md',
    '#fenced',
    '```',
    '',
    '<span style="color:#css">x</span> <!-- #comment -->',
    '',
    '#after',
  ].join('\n');
  const s = state(raw);
  assert.deepEqual(sourceInlineTagSpans(s).map((span) => [s.sliceDoc(span.from, span.to), span.tag]), [
    ['#one', 'one'],
    ['#日本語', '日本語'],
    ['#after', 'after'],
  ]);
  const fenceLine = s.doc.line(4);
  assert.deepEqual(sourceInlineTagSpans(s, [{ from: fenceLine.from, to: fenceLine.to }]), []);
  const firstLine = s.doc.line(1);
  const one = s.sliceDoc(firstLine.from, firstLine.to).indexOf('#one');
  assert.deepEqual(
    sourceInlineTagSpans(s, [{ from: firstLine.from + one, to: firstLine.from + one + 4 }]).map((span) => span.tag),
    ['one']
  );
  const capacities = state('[[tag/Linux Kernel]] and [[tag/CPU Scheduler]] and [[Wiki]]');
  assert.deepEqual(sourceInlineTagSpans(capacities).map((span) => span.tag), ['Linux Kernel', 'CPU Scheduler']);
});

test('inline tag completion options filter tags by query and format spaced tags with brackets', () => {
  const tags = [
    ['work', 5],
    ['workshop', 2],
    ['日本語タグ', 3],
    ['spaced tag', 4],
    ['Mixed Case', 3],
    ['bad]tag', 1],
    ['alpha', 1],
    ['beta', 1],
    ['gamma', 1],
    ['delta', 1],
    ['epsilon', 1],
  ];
  assert.deepEqual(
    inlineTagCompletionOptions(tags, 'wor', false).map((option) => [option.tag, option.label, option.create === true]),
    [['work', '#work', false], ['workshop', '#workshop', false], ['wor', '#wor', true]]
  );
  assert.deepEqual(
    inlineTagCompletionOptions(tags, '語', false).map((option) => option.label),
    ['#日本語タグ', '#語']
  );
  assert.deepEqual(
    inlineTagCompletionOptions(tags, 'spa', false).map((option) => option.label),
    ['#[spaced tag]', '#spa']
  );
  assert.deepEqual(
    inlineTagCompletionOptions(tags, 'spa', true).map((option) => option.label),
    ['#[spaced tag]', '#[spa]']
  );
  assert.deepEqual(
    inlineTagCompletionOptions(tags, 'spa', true, true).map((option) => option.label),
    ['[[tag/spaced tag]]', '[[tag/spa]]']
  );
  assert.deepEqual(
    inlineTagCompletionOptions(tags, 'mix', false).map((option) => option.tag),
    ['Mixed Case', 'mix'],
    'existing tag names keep their original casing; the typed word remains a new-tag candidate'
  );
  assert.deepEqual(
    inlineTagCompletionOptions(tags, 'wor', true).map((option) => option.label),
    ['#[work]', '#[workshop]', '#[wor]']
  );
  assert.deepEqual(
    inlineTagCompletionOptions(tags, 'spaced tag', false).map((option) => option.tag),
    ['spaced tag'],
    'an exact existing tag does not get a duplicate create option'
  );
  assert.equal(inlineTagCompletionOptions(tags, '', false).length, 8);
  assert.ok(inlineTagCompletionOptions(tags, '', false).every((option) => !option.tag.includes(']')));
  assert.deepEqual(
    inlineTagCompletionOptions(tags, 'zzz', false).map((option) => [option.tag, option.label, option.create === true]),
    [['zzz', '#zzz', true]]
  );
});

test('inline tag completion result resolves the typed query, brackets and code context', () => {
  const tags = [['work', 2], ['spaced tag', 1]];
  const simple = state('hello #wo§');
  assert.deepEqual(
    inlineTagCompletionResult(simple, simple.selection.main.head, tags)?.options.map((option) => [option.label, option.create === true]),
    [['#work', false], ['#wo', true]]
  );
  const bracketed = state('hello #[spa§');
  const bracketResult = inlineTagCompletionResult(bracketed, bracketed.selection.main.head, tags);
  assert.equal(bracketResult.from, 6);
  assert.deepEqual(bracketResult.options.map((option) => option.label), ['#[spaced tag]', '#[spa]']);
  const capacities = state('hello [[tag/spa§');
  const capacitiesResult = inlineTagCompletionResult(capacities, capacities.selection.main.head, tags);
  assert.equal(capacitiesResult.from, 6);
  assert.deepEqual(capacitiesResult.options.map((option) => option.label), ['[[tag/spaced tag]]', '[[tag/spa]]']);
  const url = state('https://example.com/?q=#wo§');
  assert.equal(inlineTagCompletionResult(url, url.selection.main.head, tags), null);
  const code = state('`#wo§`');
  assert.equal(inlineTagCompletionResult(code, code.selection.main.head, tags), null);
  const fence = state('```\n#wo§\n```');
  assert.equal(inlineTagCompletionResult(fence, fence.selection.main.head, tags), null);
  const wiki = state('[[#wo§');
  assert.equal(inlineTagCompletionResult(wiki, wiki.selection.main.head, tags), null);
});
