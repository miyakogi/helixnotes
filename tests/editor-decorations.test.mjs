import assert from 'node:assert/strict';
import test from 'node:test';
import { Schema } from '@tiptap/pm/model';
import { EditorState, TextSelection } from '@tiptap/pm/state';
import { buildInlineTagDecorations, buildTaskMetaDecorations, focusedPlaceholderDecorations } from '../src/lib/editor/decorations.ts';

const schema = new Schema({
  nodes: {
    doc: { content: 'block+' },
    paragraph: { group: 'block', content: 'inline*' },
    heading: { group: 'block', content: 'inline*' },
    codeBlock: { group: 'block', content: 'text*' },
    taskList: { group: 'block', content: 'taskItem+' },
    taskItem: { content: 'paragraph block*' },
    text: { group: 'inline' },
  },
  marks: { bold: {}, code: {}, wikiLink: {} },
});
const p = (value = '') => schema.node('paragraph', null, value ? schema.text(value) : undefined);
const item = (...children) => schema.node('taskItem', null, children);
const list = (...items) => schema.node('taskList', null, items);

test('task decorations include nested tasks once, but never style ordinary prose tokens', () => {
  const doc = schema.node('doc', null, [
    p('ordinary !high due:2026-09-27'),
    list(item(p('parent !low'), list(item(p('nested !high due:2026-09-28')))), item(p('sibling !med'))),
    p('ordinary !low'),
  ]);
  const tokens = buildTaskMetaDecorations(doc).find().map(({ from, to }) => doc.textBetween(from, to));
  assert.deepEqual(tokens, ['!low', '!high', 'due:2026-09-28', '!med']);
  assert.deepEqual(buildTaskMetaDecorations(schema.node('doc', null, [p('!high'), p('due:2026-09-27')])).find(), []);
});

test('task decorations dim the full datetime due token, not just its date part', () => {
  const doc = schema.node('doc', null, [
    list(item(p('ship !high due:2026-12-14T15:00')), item(p('plain due:2026-12-15'))),
  ]);
  const tokens = buildTaskMetaDecorations(doc).find().map(({ from, to }) => doc.textBetween(from, to));
  assert.deepEqual(tokens, ['!high', 'due:2026-12-14T15:00', 'due:2026-12-15']);
});

test('task decorations dim recur and until tokens', () => {
  const doc = schema.node('doc', null, [
    list(item(p('water due:2026-12-14T15:00 recur:weekly recur:banana until:2027-01-14 UNTIL:2028-01-14'))),
  ]);
  const tokens = buildTaskMetaDecorations(doc).find().map(({ from, to }) => doc.textBetween(from, to));
  assert.deepEqual(tokens, ['due:2026-12-14T15:00', 'recur:weekly', 'recur:banana', 'until:2027-01-14', 'UNTIL:2028-01-14']);
});

test('inline tag decorations cover prose tags once and skip code and wiki links', () => {
  const bold = schema.marks.bold.create();
  const code = schema.marks.code.create();
  const wiki = schema.marks.wikiLink.create();
  const doc = schema.node('doc', null, [
    p('#work and #日本語 plus #[spaced tag]'),
    schema.node('heading', { level: 2 }, [schema.text('Heading #heading-tag')]),
    schema.node('paragraph', null, [schema.text('#plain '), schema.text('#code-tag', [code]), schema.text(' #bold-tag', [bold])]),
    schema.node('paragraph', null, [schema.text('[[#wiki-tag]]', [wiki]), schema.text(' #after')]),
    schema.node('codeBlock', null, [schema.text('#block-tag')]),
  ]);
  const decorations = buildInlineTagDecorations(doc).find();
  assert.deepEqual(
    decorations.map((dec) => [doc.textBetween(dec.from, dec.to), dec.type.attrs['data-inline-tag']]),
    [
      ['#work', 'work'],
      ['#日本語', '日本語'],
      ['#[spaced tag]', 'spaced tag'],
      ['#heading-tag', 'heading-tag'],
      ['#plain', 'plain'],
      ['#bold-tag', 'bold-tag'],
      ['#after', 'after'],
    ]
  );
  assert.ok(decorations.every((dec) => dec.type.attrs.class === 'inline-tag'));
});

test('Capacities tag references get inline-tag decorations while plain wiki links stay plain', () => {
  const doc = schema.node('doc', null, [
    p('See [[tag/Linux Kernel]] and [[Wiki Link]] and [[tag/CPU]]'),
  ]);
  const decorations = buildInlineTagDecorations(doc).find();
  assert.deepEqual(
    decorations.map((dec) => [doc.textBetween(dec.from, dec.to), dec.type.attrs['data-inline-tag']]),
    [
      ['[[tag/Linux Kernel]]', 'Linux Kernel'],
      ['[[tag/CPU]]', 'CPU'],
    ]
  );
});

test('placeholder follows an empty nested paragraph and disappears when that paragraph gains content', () => {
  const doc = schema.node('doc', null, [p('before'), list(item(p()))]);
  let emptyPosition;
  doc.descendants((node, pos) => { if (node.type.name === 'paragraph' && !node.content.size) emptyPosition = pos; });
  let state = EditorState.create({ doc, selection: TextSelection.create(doc, emptyPosition + 1) });
  const decorations = focusedPlaceholderDecorations(state).find();
  assert.deepEqual(decorations.map(({ from, to }) => [from, to]), [[emptyPosition, emptyPosition + 2]]);
  state = state.apply(state.tr.insertText('written'));
  assert.deepEqual(focusedPlaceholderDecorations(state).find(), []);
  state = state.apply(state.tr.setSelection(TextSelection.create(state.doc, 1)));
  assert.deepEqual(focusedPlaceholderDecorations(state).find(), []);
});
