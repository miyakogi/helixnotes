import assert from 'node:assert/strict';
import test from 'node:test';
import { Schema } from '@tiptap/pm/model';
import { EditorState, TextSelection } from '@tiptap/pm/state';
import { rangeHasBlockedMarks, textCompletionContext } from '../src/lib/editor/completionContext.ts';

const schema = new Schema({
  nodes: {
    doc: { content: 'block+' },
    paragraph: { group: 'block', content: 'inline*' },
    heading: { group: 'block', content: 'inline*' },
    codeBlock: { group: 'block', content: 'text*', code: true },
    mathBlock: { group: 'block', content: 'text*' },
    text: { group: 'inline' },
  },
  marks: { bold: {}, code: {}, wikiLink: {} },
});

const p = (...children) => schema.node('paragraph', null, children);
const text = (value, marks = []) => schema.text(value, marks);
const codeMark = schema.marks.code.create();
const wikiMark = schema.marks.wikiLink.create();

function stateFor(doc, pos, selectionEnd = pos) {
  return EditorState.create({
    doc,
    selection: TextSelection.create(doc, pos, selectionEnd),
  });
}

test('plain paragraphs and headings return the text before the caret', () => {
  const doc = schema.node('doc', null, [p(text('hello [[world'), text('!'))]);
  const state = stateFor(doc, 1 + 'hello [[world'.length);
  const context = textCompletionContext(state, { allowedParents: ['paragraph', 'heading'] });
  assert.equal(context?.textBefore, 'hello [[world');
  assert.equal(context?.resolvedFrom.parent.type.name, 'paragraph');

  const heading = schema.node('doc', null, [schema.node('heading', { level: 2 }, [text('[[head')])]);
  const headingState = stateFor(heading, 1 + 6);
  assert.equal(textCompletionContext(headingState, { allowedParents: ['paragraph'] }), null);
  assert.equal(textCompletionContext(headingState, { allowedParents: ['paragraph', 'heading'] })?.textBefore, '[[head');
});

test('completion context rejects code blocks, math blocks, non-empty selections and uneditable states', () => {
  const codeDoc = schema.node('doc', null, [schema.node('codeBlock', null, [text('[[code')])]);
  assert.equal(textCompletionContext(stateFor(codeDoc, 1 + 6)), null);
  const mathDoc = schema.node('doc', null, [schema.node('mathBlock', null, [text('[[math')])]);
  assert.equal(textCompletionContext(stateFor(mathDoc, 1 + 6)), null);

  const doc = schema.node('doc', null, [p(text('[[note'))]);
  const state = stateFor(doc, 3);
  assert.equal(textCompletionContext(state, { editable: false }), null);
  assert.equal(textCompletionContext(state, { composing: true }), null);
  const selected = stateFor(doc, 1, 4);
  assert.equal(textCompletionContext(selected), null);
});

test('completion context rejects inline code and existing wiki-link marks, including ranged prefixes', () => {
  const codeDoc = schema.node('doc', null, [p(text('code ', []), text('[[tag', [codeMark]))]);
  const codeState = stateFor(codeDoc, 1 + 'code [[tag'.length);
  assert.equal(textCompletionContext(codeState), null);
  assert.equal(rangeHasBlockedMarks(codeState, 1 + 'code '.length, 1 + 'code [[tag'.length), true);

  const wikiDoc = schema.node('doc', null, [p(text('see ', []), text('[[Note]]', [wikiMark]), text(' tail'))]);
  const wikiState = stateFor(wikiDoc, 1 + 'see [[Note]] tail'.length);
  assert.equal(textCompletionContext(wikiState)?.textBefore, 'see [[Note]] tail');
  assert.equal(rangeHasBlockedMarks(wikiState, 1 + 'see '.length, 1 + 'see [[Note]]'.length), true);
  assert.equal(rangeHasBlockedMarks(wikiState, 1 + 'see [[Note]] tail'.length - 4, 1 + 'see [[Note]] tail'.length), false);
});
