import assert from 'node:assert/strict';
import test from 'node:test';
import { wikiLinkAttributes, wikiLinkMarkup } from '../src/lib/editor/wikiLinks.ts';

const notes = [
	{ path: 'Note.md', title: 'Note' },
	{ path: 'folder/Dup.md', title: 'Dup' },
	{ path: 'other/Dup.md', title: 'Dup' },
];

test('builds a plain wiki link for a unique title', () => {
	assert.deepEqual(wikiLinkAttributes(notes[0], notes), {
		text: 'Note',
		attrs: { title: 'Note', path: 'Note.md', aliased: false },
	});
});

test('uses the selected text as an alias when it differs from the target', () => {
	assert.deepEqual(wikiLinkAttributes(notes[0], notes, 'my link'), {
		text: 'my link',
		attrs: { title: 'Note', path: 'Note.md', aliased: true },
	});
	assert.deepEqual(wikiLinkAttributes(notes[0], notes, 'Note'), {
		text: 'Note',
		attrs: { title: 'Note', path: 'Note.md', aliased: false },
	});
});

test('qualifies duplicate titles with the vault-relative path', () => {
	assert.deepEqual(wikiLinkAttributes(notes[1], notes), {
		text: 'Dup',
		attrs: { title: 'folder/Dup', path: 'folder/Dup.md', aliased: true },
	});
	assert.deepEqual(wikiLinkAttributes(notes[1], notes, 'selected'), {
		text: 'selected',
		attrs: { title: 'folder/Dup', path: 'folder/Dup.md', aliased: true },
	});
});

test('keeps heading or block anchors when retargeting a wiki link', () => {
	assert.deepEqual(wikiLinkAttributes(notes[0], notes, undefined, '#Heading'), {
		text: 'Note#Heading',
		attrs: { title: 'Note#Heading', path: 'Note.md', aliased: false },
	});
	assert.deepEqual(wikiLinkAttributes(notes[0], notes, 'See', '^block'), {
		text: 'See',
		attrs: { title: 'Note^block', path: 'Note.md', aliased: true },
	});
});

test('renders raw wiki-link markup for copying', () => {
	assert.equal(wikiLinkMarkup('Note', 'Note', false), '[[Note]]');
	assert.equal(wikiLinkMarkup('Note', 'Alias', false), '[[Note|Alias]]');
	assert.equal(wikiLinkMarkup('folder/Dup', 'Dup', true), '[[folder/Dup|Dup]]');
	assert.equal(wikiLinkMarkup('', 'Only text', false), '[[Only text]]');
});
