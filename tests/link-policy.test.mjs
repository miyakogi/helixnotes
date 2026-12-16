import assert from 'node:assert/strict';
import test from 'node:test';
import { isAutoLinkUrl, isExternalLinkInput } from '../src/lib/editor/linkPolicy.ts';

test('auto-linking prose only matches explicit http(s) URLs', () => {
	assert.equal(isAutoLinkUrl('https://example.com'), true);
	assert.equal(isAutoLinkUrl('http://example.com'), true);
	assert.equal(isAutoLinkUrl('example.com'), false);
	assert.equal(isAutoLinkUrl('www.example.com'), false);
	assert.equal(isAutoLinkUrl('TestLink'), false);
});

test('the link modal treats only explicit schemes as external links', () => {
	assert.equal(isExternalLinkInput('https://example.com'), true);
	assert.equal(isExternalLinkInput('http://example.com'), true);
	assert.equal(isExternalLinkInput('mailto:a@example.com'), true);
	assert.equal(isExternalLinkInput('TestLink'), false);
	assert.equal(isExternalLinkInput('My Note'), false);
	assert.equal(isExternalLinkInput('example.com'), false);
	assert.equal(isExternalLinkInput('www.example.com'), false);
	assert.equal(isExternalLinkInput('folder/note'), false);
});
