import assert from 'node:assert/strict';
import test from 'node:test';
import { editableTargetKeepsHistoryKeys } from './history-shortcuts.ts';

const target = (matches) => ({
  isContentEditable: matches.includes('contenteditable'),
  closest: (selector) => (matches.some((match) => selector.includes(match)) ? {} : null),
});

test('the source editor keeps Alt+Left/Right for syntax movement on every platform', () => {
	assert.equal(editableTargetKeepsHistoryKeys(target(['.cm-editor']), false), true);
	assert.equal(editableTargetKeepsHistoryKeys(target(['.cm-editor']), true), true);
});

test('on Linux rich-editor and input focus yields Alt+Left/Right to history navigation', () => {
	assert.equal(editableTargetKeepsHistoryKeys(target(['contenteditable']), false), false);
	assert.equal(editableTargetKeepsHistoryKeys(target(['input']), false), false);
	assert.equal(editableTargetKeepsHistoryKeys(target(['textarea']), false), false);
});

test('on macOS editable surfaces keep Alt+Left/Right for word movement', () => {
	assert.equal(editableTargetKeepsHistoryKeys(target(['contenteditable']), true), true);
	assert.equal(editableTargetKeepsHistoryKeys(target(['input']), true), true);
	assert.equal(editableTargetKeepsHistoryKeys(target(['textarea']), true), true);
});

test('non-editable targets and missing targets never keep the history keys', () => {
	assert.equal(editableTargetKeepsHistoryKeys(target([]), true), false);
	assert.equal(editableTargetKeepsHistoryKeys(target([]), false), false);
	assert.equal(editableTargetKeepsHistoryKeys(null, false), false);
	assert.equal(editableTargetKeepsHistoryKeys(null, true), false);
});
