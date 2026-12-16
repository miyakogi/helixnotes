import assert from 'node:assert/strict';
import test from 'node:test';
import {
	WIKI_LINK_SUGGESTION_LIMIT,
	parseWikiLinkQuery,
	rankWikiNotes,
	wikiLinkCreateTitleFor,
	wikiLinkFolderPath,
} from '../src/lib/editor/wikiLinkSuggest.ts';

const notes = [
	{ path: 'Note.md', title: 'Note' },
	{ path: 'Note 2.md', title: 'Note 2' },
	{ path: 'My Note.md', title: 'My Note' },
	{ path: 'folder/Alpha.md', title: 'Alpha' },
	{ path: 'folder/Sub/Note.md', title: 'Note' },
];

test('parses alias, heading and block anchors from a wiki query', () => {
	assert.deepEqual(parseWikiLinkQuery('Note'), {
		raw: 'Note', reference: 'Note', hasAlias: false, display: 'Note', title: 'Note', anchor: '', basename: 'Note',
	});
	assert.deepEqual(parseWikiLinkQuery('Note|Alias'), {
		raw: 'Note|Alias', reference: 'Note', hasAlias: true, display: 'Alias', title: 'Note', anchor: '', basename: 'Note',
	});
	assert.deepEqual(parseWikiLinkQuery('folder/Note#Heading|Alias'), {
		raw: 'folder/Note#Heading|Alias',
		reference: 'folder/Note#Heading',
		hasAlias: true,
		display: 'Alias',
		title: 'folder/Note',
		anchor: '#Heading',
		basename: 'Note',
	});
	assert.deepEqual(parseWikiLinkQuery('Note^block'), {
		raw: 'Note^block', reference: 'Note^block', hasAlias: false, display: 'Note^block', title: 'Note', anchor: '^block', basename: 'Note',
	});
	assert.equal(parseWikiLinkQuery('   ').basename, '');
});

test('ranks exact, prefix, word-start and contains matches before path matches', () => {
	assert.deepEqual(rankWikiNotes(notes, 'note').map(n => n.path), [
		'Note.md',
		'folder/Sub/Note.md',
		'Note 2.md',
		'My Note.md',
	]);
	// Alias and heading parts do not affect matching.
	assert.deepEqual(rankWikiNotes(notes, 'Note#Heading|Alias').map(n => n.path), ['Note.md', 'folder/Sub/Note.md', 'Note 2.md', 'My Note.md']);
});

test('matches vault-relative paths when no title matches', () => {
	assert.deepEqual(rankWikiNotes(notes, 'folder/alpha').map(n => n.path), ['folder/Alpha.md']);
	assert.deepEqual(rankWikiNotes(notes, 'Sub/Note').map(n => n.path), ['folder/Sub/Note.md']);
});

test('empty queries list all notes in vault order and the limit is applied', () => {
	assert.deepEqual(rankWikiNotes(notes, '').map(n => n.path), notes.map(n => n.path));
	assert.equal(rankWikiNotes(notes, '', 2).length, 2);
	assert.equal(WIKI_LINK_SUGGESTION_LIMIT, 12);
});

test('create title appears for new names even when partial matches exist', () => {
	assert.equal(wikiLinkCreateTitleFor('New', notes), 'New');
	assert.equal(wikiLinkCreateTitleFor('New|Alias', notes), 'New');
	assert.equal(wikiLinkCreateTitleFor('New#Heading', notes), 'New');
	assert.equal(wikiLinkCreateTitleFor('folder/New', notes), 'New');
	assert.equal(wikiLinkCreateTitleFor('', notes), null);
	assert.equal(wikiLinkCreateTitleFor('|', notes), null);
});

test('create title is hidden when an exact title or path already exists', () => {
	assert.equal(wikiLinkCreateTitleFor('Note', notes), null);
	assert.equal(wikiLinkCreateTitleFor('note', notes), null);
	assert.equal(wikiLinkCreateTitleFor('Note|Alias', notes), null);
	assert.equal(wikiLinkCreateTitleFor('Note#Heading', notes), null);
	assert.equal(wikiLinkCreateTitleFor('folder/Alpha', notes), null);
});

test('folder path shows the parent folder with a trailing slash', () => {
	assert.equal(wikiLinkFolderPath({ path: 'folder/sub/Note.md', title: 'Note' }), 'folder/sub/');
	assert.equal(wikiLinkFolderPath({ path: 'folder\\Note.md', title: 'Note' }), 'folder/');
	assert.equal(wikiLinkFolderPath({ path: 'Note.md', title: 'Note' }), '');
	assert.equal(wikiLinkFolderPath({ path: '', title: 'Note' }), '');
});
