import assert from 'node:assert/strict';
import test from 'node:test';
import { Schema } from '@tiptap/pm/model';
import { EditorState } from '@tiptap/pm/state';
import { convertTypedListItemToTask } from '../src/lib/editor/mixedLists.ts';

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

const paragraph = (text = '') => schema.nodes.paragraph.create(null, text ? schema.text(text) : []);
const bulletList = (...items) => schema.nodes.bulletList.create(null, items.map((item) => schema.nodes.listItem.create(null, paragraph(item))));
const stateFor = (doc) => EditorState.create({ doc });

function positionOf(doc, needle) {
	let found = -1;
	doc.descendants((node, pos) => {
		if (found >= 0) return false;
		if (node.isText && node.text?.includes(needle)) found = pos + node.text.indexOf(needle);
		return true;
	});
	assert.notEqual(found, -1, `text not found: ${needle}`);
	return found;
}

test('typing a task marker in a bullet list converts only that item', () => {
	const doc = schema.nodes.doc.create(null, [bulletList('before'), bulletList('[ ]'), bulletList('after')]);
	const state = stateFor(doc);
	const from = positionOf(doc, '[ ]');
	const tr = state.tr;
	assert.equal(convertTypedListItemToTask(schema, doc, tr, from, from + 3, false), true);
	const names = [];
	tr.doc.forEach((node) => names.push(node.type.name));
	assert.deepEqual(names, ['bulletList', 'taskList', 'bulletList']);
	const taskList = tr.doc.child(1);
	assert.equal(taskList.child(0).type.name, 'taskItem');
	assert.equal(taskList.child(0).attrs.checked, false);
	assert.equal(taskList.child(0).textContent, '');
	assert.equal(tr.doc.child(0).textContent, 'before');
	assert.equal(tr.doc.child(2).textContent, 'after');
	assert.equal(tr.selection.$from.parent.type.name, 'paragraph');
	assert.equal(tr.selection.$from.parentOffset, 0);
});

test('checked markers preserve trailing text and the cursor moves to its start', () => {
	const doc = schema.nodes.doc.create(null, [bulletList('plain', '[X]todo')]);
	const state = stateFor(doc);
	const from = positionOf(doc, '[X]');
	const tr = state.tr;
	assert.equal(convertTypedListItemToTask(schema, doc, tr, from, from + 3, true), true);
	const types = [];
	tr.doc.forEach((node) => types.push(node.type.name));
	assert.deepEqual(types, ['bulletList', 'taskList']);
	const task = tr.doc.child(1).child(0);
	assert.equal(task.attrs.checked, true);
	assert.equal(task.textContent, 'todo');
	assert.equal(tr.selection.$from.parent.textContent, 'todo');
	assert.equal(tr.selection.$from.parentOffset, 0);
});

test('a task marker outside a bullet list item is left alone', () => {
	const doc = schema.nodes.doc.create(null, [paragraph('[ ] text')]);
	const state = stateFor(doc);
	const from = positionOf(doc, '[ ]');
	const tr = state.tr;
	assert.equal(convertTypedListItemToTask(schema, doc, tr, from, from + 3, false), false);
	assert.equal(tr.steps.length, 0);
	const orderedDoc = schema.nodes.doc.create(null, [schema.nodes.orderedList.create(null, [schema.nodes.listItem.create(null, paragraph('[ ] text'))])]);
	const orderedTr = stateFor(orderedDoc).tr;
	assert.equal(convertTypedListItemToTask(schema, orderedDoc, orderedTr, 3, 6, false), false);
	assert.equal(orderedTr.steps.length, 0);
});
