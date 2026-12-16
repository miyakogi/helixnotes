import assert from 'node:assert/strict';
import test from 'node:test';
import {
	matchesTaskDueFilter,
	taskDueDateKey,
	taskDueDatePart,
	taskDueTimePart,
	taskDueSortValue,
	formatTaskDue,
	isTaskDueOverdue,
	collectDueTaskNotifications,
	moveTaskDueToDate,
	TASK_DUE_DECORATION_RE,
	shouldSendDailyOverdueNotification,
	collectOverdueTasks,
	summarizeOverdueTasks,
} from './task-filter.ts';
import { formatLocalDate } from './time.ts';

const today = '2027-01-01';
const dates = [null, '2026-12-31', today, '2027-01-02'];

test('Today includes only tasks due on the current local day', () => {
  assert.deepEqual(dates.filter(due => matchesTaskDueFilter(due, 'today', today)), [today]);
});

test('Overdue excludes today, future dates, and undated tasks across a year boundary', () => {
  assert.deepEqual(dates.filter(due => matchesTaskDueFilter(due, 'overdue', today)), ['2026-12-31']);
});

test('Overdue never includes a completed task, while Today and all still do', () => {
  assert.equal(matchesTaskDueFilter('2026-12-31', 'overdue', today, false), true);
  assert.equal(matchesTaskDueFilter('2026-12-31', 'overdue', today, true), false);
  assert.equal(matchesTaskDueFilter(today, 'today', today, true), true);
  assert.equal(matchesTaskDueFilter('2026-12-31', 'all', today, true), true);
});

test('clearing the date filter restores dated and undated tasks', () => {
  assert.equal(matchesTaskDueFilter(null, 'all', today), true);
  assert.equal(matchesTaskDueFilter('2027-01-02', 'all', today), true);
});

test('datetime due values group by their local calendar date', () => {
	assert.equal(taskDueDateKey('2027-01-01'), '2027-01-01');
	assert.equal(taskDueDateKey('2027-01-01T15:00'), '2027-01-01');
	assert.equal(taskDueDateKey('2027-01-01T15:00:30'), '2027-01-01');
	assert.equal(taskDueDateKey('2027-01-01T01:00:00+09:00'), formatLocalDate(new Date('2027-01-01T01:00:00+09:00')));
	assert.equal(taskDueDateKey('2027-01-01T00:30:00Z'), formatLocalDate(new Date('2027-01-01T00:30:00Z')));
	assert.equal(taskDueDateKey(null), null);
});

test('today filter includes datetime dues on the local day', () => {
	const dues = ['2026-12-31T23:59', '2027-01-01T00:00', '2027-01-01T15:00', '2027-01-02T00:00'];
	assert.deepEqual(
		dues.filter((due) => matchesTaskDueFilter(due, 'today', today)),
		['2027-01-01T00:00', '2027-01-01T15:00'],
	);
});

test('overdue compares datetimes by instant but date-only dues by day', () => {
	const now = new Date(2027, 0, 1, 10, 0);
	assert.equal(isTaskDueOverdue('2027-01-01T09:00', today, false, now), true);
	assert.equal(isTaskDueOverdue('2027-01-01T11:00', today, false, now), false);
	assert.equal(isTaskDueOverdue('2027-01-01', today, false, now), false);
	assert.equal(isTaskDueOverdue('2026-12-31', today, false, now), true);
	assert.equal(isTaskDueOverdue('2027-01-01T09:00', today, true, now), false);
	assert.equal(matchesTaskDueFilter('2027-01-01T09:00', 'overdue', today, false, now), true);
});

test('due parts and display formatting split date and local time', () => {
	assert.equal(taskDueDatePart('2027-01-01T15:00'), '2027-01-01');
	assert.equal(taskDueTimePart('2027-01-01T15:00'), '15:00');
	assert.equal(taskDueTimePart('2027-01-01'), '');
	assert.equal(taskDueDatePart(null), '');
	assert.equal(formatTaskDue('2027-01-01'), '2027-01-01');
	assert.equal(formatTaskDue('2027-01-01T15:00'), '2027-01-01 15:00');
	assert.equal(formatTaskDue('2027-01-01T15:00:30'), '2027-01-01 15:00');
	assert.equal(formatTaskDue(null), null);
});

test('due sort values order date-only midnight before same-day times', () => {
	assert.ok(taskDueSortValue('2027-01-01') < taskDueSortValue('2027-01-01T15:00'));
	assert.ok(taskDueSortValue('2027-01-01T15:00') < taskDueSortValue('2027-01-02'));
	assert.equal(taskDueSortValue(null), Number.MAX_SAFE_INTEGER);
});

test('due decoration pattern covers date and datetime forms in full', () => {
	for (const due of [
		'due:2026-12-14',
		'due:2026-12-14T15:00',
		'due:2026-12-14T15:00:30',
		'due:2026-12-14T15:00Z',
		'due:2026-12-14T15:00+09:00',
		'due:2026-12-14T15:00+0900',
	]) {
		const match = [...`Task ${due} end`.matchAll(TASK_DUE_DECORATION_RE)][0];
		assert.equal(match?.[0], due, due);
	}
});

test('due notifications only fire for datetime dues crossed in the check window', () => {
	const task = (due, completed = false) => ({
		note_path: 'A.md',
		note_title: 'A',
		line: 1,
		text: 'Ship',
		completed,
		due,
		priority: null,
	});
	const since = new Date(2027, 0, 1, 10, 0).getTime();
	const now = new Date(2027, 0, 1, 10, 5).getTime();
	const tasks = [
		task('2027-01-01T09:59'), // before window
		task('2027-01-01T10:00'), // exactly at window start: already covered by the previous check
		task('2027-01-01T10:03'), // inside window
		task('2027-01-01T10:05'), // exactly now
		task('2027-01-01T10:06'), // future
		task('2027-01-01'), // date-only never notifies
		task('2027-01-01T10:02', true), // completed
		task(null),
	];
	const due = collectDueTaskNotifications(tasks, since, now);
	assert.deepEqual(due.map((t) => t.due), ['2027-01-01T10:03', '2027-01-01T10:05']);
});

test('due notifications parse zoned datetimes as instants', () => {
	const task = {
		note_path: 'A.md',
		note_title: 'A',
		line: 1,
		text: 'Ship',
		completed: false,
		due: '2027-01-01T01:03:00+09:00',
		priority: null,
	};
	const instant = new Date('2027-01-01T01:03:00+09:00').getTime();
	assert.equal(collectDueTaskNotifications([task], instant - 60_000, instant + 60_000).length, 1);
	assert.equal(collectDueTaskNotifications([task], instant, instant + 60_000).length, 0);
});

test('moving a due to another day keeps the datetime time suffix', () => {
  assert.equal(moveTaskDueToDate('2027-01-01T15:30', '2027-01-03'), '2027-01-03T15:30');
  assert.equal(moveTaskDueToDate('2027-01-01T15:30:45Z', '2027-01-03'), '2027-01-03T15:30:45Z');
  assert.equal(moveTaskDueToDate('2027-01-01T15:30', '2027-01-01'), '2027-01-01T15:30');
  assert.equal(moveTaskDueToDate('2027-01-01', '2027-01-03'), '2027-01-03');
  assert.equal(moveTaskDueToDate('2027-01-01', '2027-01-01'), '2027-01-01');
  assert.equal(moveTaskDueToDate(null, '2027-01-03'), '2027-01-03');
});

test('task date keys use the local calendar rather than a locale-specific display string', () => {
  assert.equal(formatLocalDate(new Date(2026, 11, 31, 23, 59)), '2026-12-31');
  assert.equal(formatLocalDate(new Date(2027, 0, 1, 0, 0)), '2027-01-01');
});

test('daily overdue notifications wait for the configured local time and fire once per day', () => {
	const morning = new Date(2027, 0, 1, 8, 59);
	const atTime = new Date(2027, 0, 1, 9, 0);
	const later = new Date(2027, 0, 1, 23, 30);
	assert.equal(shouldSendDailyOverdueNotification('09:00', morning, null), false);
	assert.equal(shouldSendDailyOverdueNotification('09:00', atTime, null), true);
	assert.equal(shouldSendDailyOverdueNotification('09:00', later, null), true);
	assert.equal(shouldSendDailyOverdueNotification('09:00', later, '2027-01-01'), false);
	assert.equal(shouldSendDailyOverdueNotification('09:00', new Date(2027, 0, 2, 9, 0), '2027-01-01'), true);
	assert.equal(shouldSendDailyOverdueNotification('bad', atTime, null), true);
});

test('overdue task collection keeps only open past-due tasks in due order', () => {
	const now = new Date(2027, 0, 2, 12, 0);
	const today = '2027-01-02';
	const task = (overrides) => ({
		note_path: 'A.md', note_title: 'A', line: 1, text: 'Task', completed: false,
		due: '2027-01-01T10:00', ...overrides,
	});
	const tasks = [
		task({ text: 'later today', due: '2027-01-02T11:00' }),
		task({ text: 'today future', due: '2027-01-02T13:00' }),
		task({ text: 'done', due: '2027-01-01', completed: true }),
		task({ text: 'yesterday date', due: '2027-01-01', note_title: 'B' }),
		task({ text: 'old datetime', due: '2026-12-31T10:00' }),
		task({ text: 'no due', due: null }),
	];
	assert.deepEqual(collectOverdueTasks(tasks, today, now).map((t) => t.text), [
		'old datetime', 'yesterday date', 'later today',
	]);
	const summary = summarizeOverdueTasks(['a', 'b', 'c', 'd', 'e', 'f'], 5);
	assert.deepEqual(summary, { shown: ['a', 'b', 'c', 'd', 'e'], remaining: 1 });
	assert.deepEqual(summarizeOverdueTasks(['a'], 5), { shown: ['a'], remaining: 0 });
});
