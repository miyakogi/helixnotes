import assert from 'node:assert/strict';
import test from 'node:test';
import { Schema } from '@tiptap/pm/model';
import { Transform } from '@tiptap/pm/transform';
import { collectUnresolvedWikiLinkPaths } from '../src/lib/editor/wikiLinkPaths.ts';
import { resolveWikiLinkPath } from '../src/lib/editor/markdownParser.ts';

const schema = new Schema({
	nodes: {
		doc: { content: 'block+' },
		paragraph: { group: 'block', content: 'inline*' },
		text: { group: 'inline' },
	},
	marks: {
		wikiLink: {
			attrs: { title: { default: null }, path: { default: null }, aliased: { default: false } },
			excludes: 'wikiLink',
		},
		link: {},
	},
});

const wiki = schema.marks.wikiLink;
const marked = (text, attrs) => schema.text(text, [wiki.create(attrs)]);
const paragraph = (...children) => schema.node('paragraph', null, children);

const notes = [
	{ path: 'folder/Note.md', title: 'Note' },
	{ path: 'deep/nested/Note.md', title: 'Note' },
	{ path: 'Resolved.md', title: 'Resolved' },
];

function pathsAfterUpdates(doc, updates) {
	const tr = new Transform(doc);
	for (const update of updates) {
		tr.removeMark(update.from, update.to, update.previous).addMark(update.from, update.to, update.mark);
	}
	const paths = [];
	tr.doc.descendants((node) => {
		if (!node.isText) return;
		const mark = wiki.isInSet(node.marks);
		if (mark) paths.push([node.text, mark.attrs.path]);
	});
	return paths;
}

test('unresolved wiki links gain their resolved path once note titles arrive', () => {
	const doc = schema.node('doc', null, [
		paragraph(
			marked('Note', { title: 'Note', path: '' }),
			schema.text(' then '),
			marked('Resolved', { title: 'Resolved', path: 'Resolved.md' }),
			schema.text(' and '),
			marked('Note#Heading', { title: 'Note#Heading', path: '' }),
			schema.text(' and '),
			marked('Missing', { title: 'Missing', path: '' }),
			schema.text(' and '),
			marked('Old target', { title: 'Resolved', path: 'moved/Resolved.md' }),
		),
	]);
	const updates = collectUnresolvedWikiLinkPaths(doc, wiki, notes);
	assert.equal(updates.length, 2);
	assert.deepEqual(pathsAfterUpdates(doc, updates), [
		['Note', 'folder/Note.md'],
		['Resolved', 'Resolved.md'],
		['Note#Heading', 'folder/Note.md'],
		['Missing', ''],
		['Old target', 'moved/Resolved.md'],
	]);
});

test('no updates are produced before titles load or when unresolved links match nothing', () => {
	const doc = schema.node('doc', null, [paragraph(marked('Note', { title: 'Note', path: '' }))]);
	assert.deepEqual(collectUnresolvedWikiLinkPaths(doc, wiki, []), []);
	const updates = collectUnresolvedWikiLinkPaths(doc, wiki, [{ path: 'Other.md', title: 'Other' }]);
	assert.deepEqual(updates, []);
});

test('wiki path resolution strips heading and block anchors and prefers exact paths', () => {
	assert.equal(resolveWikiLinkPath('Note', notes), 'folder/Note.md');
	assert.equal(resolveWikiLinkPath('deep/nested/Note#Heading', notes), 'deep/nested/Note.md');
	assert.equal(resolveWikiLinkPath('Note^block', notes), 'folder/Note.md');
	assert.equal(resolveWikiLinkPath('note', notes), 'folder/Note.md');
	assert.equal(resolveWikiLinkPath('Missing', notes), '');
});
