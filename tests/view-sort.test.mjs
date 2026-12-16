import assert from 'node:assert/strict';
import test from 'node:test';

const { isSortMode, viewSortKey, resolveViewSort, sanitizeViewSorts } = await import(
  new URL('../src/lib/utils/view-sort.ts', import.meta.url)
);

test('keys notebooks and tags individually and fixed views by mode', () => {
  assert.equal(viewSortKey('notebook', 'Work/Projects', null), 'notebook:Work/Projects');
  assert.equal(viewSortKey('tag', null, 'idea'), 'tag:idea');
  assert.equal(viewSortKey('all', 'Work', 'idea'), 'all');
  assert.equal(viewSortKey('quickaccess', null, null), 'quickaccess');
  assert.equal(viewSortKey('trash', null, null), 'trash');
});

test('a notebook or tag view without a target has no key', () => {
  assert.equal(viewSortKey('notebook', null, null), null);
  assert.equal(viewSortKey('notebook', '', null), null);
  assert.equal(viewSortKey('tag', null, undefined), null);
});

test('a view without a saved sort uses the vault-wide sort', () => {
  assert.equal(resolveViewSort({}, 'all', 'title'), 'title');
  assert.equal(resolveViewSort({ 'notebook:A': 'created' }, 'notebook:B', 'modified'), 'modified');
  assert.equal(resolveViewSort({ all: 'created' }, null, 'title'), 'title');
});

test('a saved sort applies to its own view only', () => {
  const saved = { 'notebook:A': 'title', all: 'created' };
  assert.equal(resolveViewSort(saved, 'notebook:A', 'modified'), 'title');
  assert.equal(resolveViewSort(saved, 'all', 'modified'), 'created');
  assert.equal(resolveViewSort(saved, 'trash', 'modified'), 'modified');
});

test('an invalid saved sort falls back instead of being used', () => {
  assert.equal(resolveViewSort({ all: 'bogus' }, 'all', 'modified'), 'modified');
  assert.equal(resolveViewSort({}, 'toString', 'modified'), 'modified');
});

test('sanitizing drops unknown modes and tolerates missing or malformed data', () => {
  assert.deepEqual(sanitizeViewSorts(undefined), {});
  assert.deepEqual(sanitizeViewSorts(null), {});
  assert.deepEqual(sanitizeViewSorts('title'), {});
  assert.deepEqual(sanitizeViewSorts(['title']), {});
  assert.deepEqual(
    sanitizeViewSorts({ all: 'title', 'notebook:A': 'nope', 'tag:x': 3, trash: 'custom' }),
    { all: 'title', trash: 'custom' }
  );
});

test('recognizes exactly the known sort modes', () => {
  for (const mode of ['modified', 'title', 'created', 'custom']) assert.equal(isSortMode(mode), true);
  assert.equal(isSortMode(''), false);
  assert.equal(isSortMode(undefined), false);
});
