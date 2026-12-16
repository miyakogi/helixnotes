import assert from 'node:assert/strict';
import test from 'node:test';
import { alignTrailingNewline, taskRewriteChanges } from './saved-body-sync.ts';

function applyChanges(text, changes) {
	let result = text;
	for (const change of [...changes].sort((a, b) => b.from - a.from)) {
		result = result.slice(0, change.from) + change.insert + result.slice(change.to);
	}
	return result;
}

test('task rewrite changes insert and remove recurring task lines', () => {
	const oldText = '- [x] Water due:2026-12-20 recur:weekly\n- [ ] Other\n';
	const nextText = '- [x] Water due:2026-12-20 recur:weekly\n- [ ] Water due:2026-12-27 recur:weekly\n- [ ] Other\n';
	const changes = taskRewriteChanges(oldText, nextText);
	assert.ok(changes);
	assert.equal(applyChanges(oldText, changes), nextText);
	assert.deepEqual(changes, [{ from: 40, to: 40, insert: '- [ ] Water due:2026-12-27 recur:weekly\n' }]);

	const removed = taskRewriteChanges(nextText, oldText);
	assert.ok(removed);
	assert.equal(applyChanges(nextText, removed), oldText);
});

test('task rewrite changes handle multiple spawned lines and quoted tasks', () => {
	const oldText = '- [x] A recur:daily\n> - [x] B recur:daily';
	const nextText = '- [x] A recur:daily\n- [ ] A due:2027-01-02 recur:daily\n> - [x] B recur:daily\n> - [ ] B due:2027-01-02 recur:daily';
	const changes = taskRewriteChanges(oldText, nextText);
	assert.ok(changes);
	assert.equal(applyChanges(oldText, changes), nextText);
});

test('task rewrite changes reject edits to non-task lines and report equal text', () => {
	assert.deepEqual(taskRewriteChanges('same\n', 'same\n'), []);
	assert.equal(taskRewriteChanges('hello\n', 'hello\nworld\n'), null);
	assert.equal(taskRewriteChanges('- [ ] task\n', '- [ ] changed\n'), null);
});

test('trailing newline adoption matches the editor body', () => {
	assert.equal(alignTrailingNewline('abc', 'abc\n'), 'abc');
	assert.equal(alignTrailingNewline('abc\n', 'abc'), 'abc\n');
	assert.equal(alignTrailingNewline('abc', 'def\n'), 'def');
});
