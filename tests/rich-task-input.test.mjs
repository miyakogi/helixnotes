import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { Schema } from '@tiptap/pm/model';
import { EditorState, TextSelection } from '@tiptap/pm/state';
import {
	convertTypedListItemToTask,
	createTaskListInputRule,
	mixedListBackspaceTransaction,
	nearestListItemName,
} from '../src/lib/editor/mixedLists.ts';

const schema = new Schema({
	nodes: {
		doc: { content: 'block+' },
		paragraph: { content: 'inline*', group: 'block' },
		text: { group: 'inline' },
		bulletList: { content: 'listItem+', group: 'block' },
		listItem: { content: 'paragraph block*' },
		orderedList: { content: 'listItem+', group: 'block' },
		taskList: { content: 'taskItem+', group: 'block' },
		taskItem: { attrs: { checked: { default: false } }, content: 'paragraph block*' },
	},
});

const p = (text = '') => schema.nodes.paragraph.create(null, text ? schema.text(text) : []);
const listItem = (...blocks) => schema.nodes.listItem.create(null, blocks.map((block) => typeof block === 'string' ? p(block) : block));
const bulletList = (...items) => schema.nodes.bulletList.create(null, items.map((item) => typeof item === 'string' ? listItem(item) : item));
const taskItem = (text = '', checked = false, ...extra) => schema.nodes.taskItem.create({ checked }, [p(text), ...extra]);
const taskList = (...items) => schema.nodes.taskList.create(null, items);
const doc = (...blocks) => schema.nodes.doc.create(null, blocks);
const stateFor = (document, cursor = 0) => EditorState.create({
	doc: document,
	selection: TextSelection.create(document, cursor),
});

function positionOf(document, needle) {
	let found = -1;
	document.descendants((node, pos) => {
		if (found >= 0) return false;
		if (node.isText && node.text?.includes(needle)) found = pos + node.text.indexOf(needle);
		return true;
	});
	assert.notEqual(found, -1, `text not found: ${needle}`);
	return found;
}

function emptyParagraphPos(document) {
	let found = -1;
	document.descendants((node, pos) => {
		if (found < 0 && node.type.name === 'paragraph' && node.childCount === 0) found = pos + 1;
	});
	assert.notEqual(found, -1, 'empty paragraph not found');
	return found;
}

function nodeTypes(node) {
	const types = [];
	node.forEach((child) => types.push(child.type.name));
	return types;
}

test('typing a task marker in a bullet list converts only that item', () => {
	const d = doc(bulletList('before'), bulletList('[ ]'), bulletList('after'));
	const state = stateFor(d);
	const from = positionOf(d, '[ ]');
	const tr = state.tr;
	assert.equal(convertTypedListItemToTask(schema, d, tr, from, from + 3, false), true);
	assert.deepEqual(nodeTypes(tr.doc), ['bulletList', 'taskList', 'bulletList']);
	const task = tr.doc.child(1).child(0);
	assert.equal(task.type.name, 'taskItem');
	assert.equal(task.attrs.checked, false);
	assert.equal(task.textContent, '');
	assert.equal(tr.doc.child(0).textContent, 'before');
	assert.equal(tr.doc.child(2).textContent, 'after');
	assert.equal(tr.selection.$from.parent.type.name, 'paragraph');
	assert.equal(tr.selection.$from.parentOffset, 0);
});

test('checked markers preserve trailing text and the cursor moves to its start', () => {
	const d = doc(bulletList('plain', '[X]todo'));
	const state = stateFor(d);
	const from = positionOf(d, '[X]');
	const tr = state.tr;
	assert.equal(convertTypedListItemToTask(schema, d, tr, from, from + 3, true), true);
	assert.deepEqual(nodeTypes(tr.doc), ['bulletList', 'taskList']);
	const task = tr.doc.child(1).child(0);
	assert.equal(task.attrs.checked, true);
	assert.equal(task.textContent, 'todo');
	assert.equal(tr.selection.$from.parent.textContent, 'todo');
	assert.equal(tr.selection.$from.parentOffset, 0);
});

test('a task marker outside a bullet list item is left alone', () => {
	for (const d of [
		doc(p('[ ] text')),
		doc(schema.nodes.orderedList.create(null, [listItem('[ ] text')])),
	]) {
		const state = stateFor(d);
		const from = positionOf(d, '[ ]');
		const tr = state.tr;
		assert.equal(convertTypedListItemToTask(schema, d, tr, from, from + 3, false), false);
		assert.equal(tr.steps.length, 0);
	}
});

test('Backspace on a nested task item restores a bullet in place', () => {
	const d = doc(bulletList(listItem('parent', taskList(taskItem()))));
	const state = stateFor(d, emptyParagraphPos(d));
	const tr = mixedListBackspaceTransaction(state);
	assert.ok(tr);
	const parent = tr.doc.child(0).child(0);
	assert.deepEqual(nodeTypes(parent), ['paragraph', 'bulletList']);
	assert.deepEqual(nodeTypes(parent.child(1).child(0)), ['paragraph']);
	assert.equal(tr.selection.$from.parent.type.name, 'paragraph');
	assert.equal(tr.selection.$from.parentOffset, 0);
});

test('Backspace on a top-level task restores a bullet', () => {
	const d = doc(taskList(taskItem()));
	const state = stateFor(d, emptyParagraphPos(d));
	const tr = mixedListBackspaceTransaction(state);
	assert.ok(tr);
	assert.deepEqual(nodeTypes(tr.doc), ['bulletList']);
	assert.equal(tr.doc.child(0).child(0).type.name, 'listItem');
	const dWithText = doc(taskList(taskItem('test')));
	const textState = stateFor(dWithText, positionOf(dWithText, 'test'));
	const textTr = mixedListBackspaceTransaction(textState);
	assert.ok(textTr);
	assert.deepEqual(nodeTypes(textTr.doc), ['bulletList']);
	assert.equal(textTr.doc.textContent, 'test');
});

test('Backspace on an auto-inserted second task restores a bullet instead of merging away', () => {
	const d = doc(taskList(taskItem('first'), taskItem()));
	const state = stateFor(d, emptyParagraphPos(d));
	const tr = mixedListBackspaceTransaction(state);
	assert.ok(tr);
	assert.deepEqual(nodeTypes(tr.doc), ['taskList', 'bulletList']);
	assert.equal(tr.doc.child(0).textContent, 'first');
	assert.equal(tr.doc.child(1).child(0).type.name, 'listItem');
	assert.equal(tr.selection.$from.parent.type.name, 'paragraph');
	assert.equal(tr.selection.$from.parentOffset, 0);
});

test('Backspace on an empty trailing bullet removes it and returns to the previous line', () => {
	const nested = doc(bulletList(listItem('parent', taskList(taskItem('test')), bulletList(''))));
	const nestedState = stateFor(nested, emptyParagraphPos(nested));
	const nestedTr = mixedListBackspaceTransaction(nestedState);
	assert.ok(nestedTr);
	assert.deepEqual(nodeTypes(nestedTr.doc.child(0).child(0)), ['paragraph', 'taskList']);
	assert.equal(nestedTr.selection.$from.parent.textContent, 'test');
	assert.equal(nestedTr.selection.$from.parentOffset, 4);

	const topLevel = doc(taskList(taskItem('test')), bulletList(''));
	const topState = stateFor(topLevel, emptyParagraphPos(topLevel));
	const topTr = mixedListBackspaceTransaction(topState);
	assert.ok(topTr);
	assert.deepEqual(nodeTypes(topTr.doc), ['taskList']);
	assert.equal(topTr.selection.$from.parent.textContent, 'test');
	assert.equal(topTr.selection.$from.parentOffset, 4);
});

test('Backspace on an empty bullet inside a task removes only that nested list', () => {
	const d = doc(taskList(taskItem('parent', false, bulletList(''))));
	const state = stateFor(d, emptyParagraphPos(d));
	const tr = mixedListBackspaceTransaction(state);
	assert.ok(tr);
	const parent = tr.doc.child(0).child(0);
	assert.deepEqual(nodeTypes(parent), ['paragraph']);
	assert.equal(tr.selection.$from.parent.textContent, 'parent');
	assert.equal(tr.selection.$from.parentOffset, 6);
});

test('ordinary list items leave Backspace to the built-in handler', () => {
	const d = doc(bulletList('before', ''));
	const state = stateFor(d, emptyParagraphPos(d));
	assert.equal(mixedListBackspaceTransaction(state), null);
	assert.equal(mixedListBackspaceTransaction(stateFor(doc(bulletList('')), emptyParagraphPos(doc(bulletList(''))))), null);
});

test('typed task conversion is not undone by Backspace', () => {
	assert.equal(createTaskListInputRule().undoable, false);
});

test('Tab shortcuts target the nearest list item type', () => {
	const d = doc(bulletList(listItem('parent', taskList(taskItem('task')))));
	const taskState = stateFor(d, positionOf(d, 'task'));
	assert.equal(nearestListItemName(taskState), 'taskItem');
	const parentState = stateFor(d, positionOf(d, 'parent'));
	assert.equal(nearestListItemName(parentState), 'listItem');
	const plain = doc(p('plain'));
	assert.equal(nearestListItemName(stateFor(plain, 1)), null);
});

test('task list layout styles only direct task items so nested bullet markers stay visible', async () => {
	const source = await readFile(new URL('../src/lib/components/Editor.svelte', import.meta.url), 'utf8');
	assert.doesNotMatch(source, /ul\[data-type="taskList"\] li/);
	assert.match(source, /ul\[data-type="taskList"\] > li > label/);
});
