import { formatLocalDate } from './time.ts';

export type TaskDueFilter = 'all' | 'today' | 'overdue';

const DATE_ONLY_RE = /^\d{4}-\d{2}-\d{2}$/;
const DATETIME_RE = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2}))?(Z|[+-]\d{2}:?\d{2})?$/;

/** Matches a full due token in task text, including the optional time/zone part. */
export const TASK_DUE_DECORATION_RE =
	/\bdue:\d{4}-\d{2}-\d{2}(?:T\d{2}:\d{2}(?::\d{2})?(?:Z|[+-]\d{2}:?\d{2})?)?\b/gi;

function zonedInstant(due: string): Date | null {
	const match = DATETIME_RE.exec(due);
	if (!match || !match[7]) return null;
	const [, year, month, day, hour, minute, second, zone] = match;
	const base = `${year}-${month}-${day}T${hour}:${minute}:${second ?? '00'}`;
	const offset = zone === 'Z' ? 'Z' : zone.includes(':') ? zone : `${zone.slice(0, 3)}:${zone.slice(3)}`;
	const instant = new Date(`${base}${offset}`);
	return Number.isNaN(instant.getTime()) ? null : instant;
}

function naiveInstant(due: string): Date | null {
	const match = DATETIME_RE.exec(due);
	if (!match || match[7]) return null;
	const [, year, month, day, hour, minute, second] = match;
	const instant = new Date(
		Number(year),
		Number(month) - 1,
		Number(day),
		Number(hour),
		Number(minute),
		Number(second ?? 0),
	);
	return Number.isNaN(instant.getTime()) ? null : instant;
}

function dueInstant(due: string): Date | null {
	return zonedInstant(due) ?? naiveInstant(due);
}

/** Local calendar day (YYYY-MM-DD) a due value belongs to, or null when undated/invalid. */
export function taskDueDateKey(due: string | null): string | null {
	if (!due) return null;
	if (DATE_ONLY_RE.test(due)) return due;
	const zoned = zonedInstant(due);
	if (zoned) return formatLocalDate(zoned);
	if (DATETIME_RE.test(due)) return due.slice(0, 10);
	return /^\d{4}-\d{2}-\d{2}/.test(due) ? due.slice(0, 10) : null;
}

export function taskDueDatePart(due: string | null): string {
	return taskDueDateKey(due) ?? '';
}

/** Move a due value to a calendar day, keeping any datetime time/zone suffix as written. */
export function moveTaskDueToDate(due: string | null, date: string): string {
	if (!due) return date;
	if (taskDueDateKey(due) === date) return due;
	const match = /^(\d{4}-\d{2}-\d{2})(.*)$/.exec(due);
	return match ? `${date}${match[2]}` : date;
}

export function taskDueTimePart(due: string | null): string {
	if (!due || DATE_ONLY_RE.test(due)) return '';
	const zoned = zonedInstant(due);
	if (zoned) {
		const hours = String(zoned.getHours()).padStart(2, '0');
		const minutes = String(zoned.getMinutes()).padStart(2, '0');
		return `${hours}:${minutes}`;
	}
	const match = DATETIME_RE.exec(due);
	return match ? `${match[4]}:${match[5]}` : '';
}

export function formatTaskDue(due: string | null): string | null {
	if (!due) return null;
	const dateKey = taskDueDateKey(due);
	if (!dateKey) return due;
	const timePart = taskDueTimePart(due);
	return timePart ? `${dateKey} ${timePart}` : dateKey;
}

export function taskDueSortValue(due: string | null): number {
	if (!due) return Number.MAX_SAFE_INTEGER;
	if (DATE_ONLY_RE.test(due)) {
		const [year, month, day] = due.split('-').map(Number);
		return new Date(year, month - 1, day).getTime();
	}
	const instant = dueInstant(due);
	return instant ? instant.getTime() : Number.MAX_SAFE_INTEGER;
}

/**
 * Overdue means late and still open: a completed task is never overdue.
 * Date-only dues compare by day; datetime dues compare by instant.
 */
export function isTaskDueOverdue(
	due: string | null,
	today: string,
	completed = false,
	now: Date = new Date(),
): boolean {
	if (!due || completed) return false;
	if (DATE_ONLY_RE.test(due)) return due < today;
	const instant = dueInstant(due);
	if (instant) return instant.getTime() < now.getTime();
	const dateKey = taskDueDateKey(due);
	return dateKey !== null && dateKey < today;
}

export interface DueNotificationTask {
	note_path: string;
	note_title: string;
	line: number;
	text: string;
	completed: boolean;
	due: string | null;
}

/**
 * Tasks whose datetime due instant falls inside (sinceMs, nowMs].
 * Date-only dues never notify; callers advance `sinceMs` after each check.
 */
export function collectDueTaskNotifications<T extends DueNotificationTask>(
	tasks: readonly T[],
	sinceMs: number,
	nowMs: number,
): T[] {
	return tasks.filter((task) => {
		if (!task.due || task.completed || DATE_ONLY_RE.test(task.due)) return false;
		const instant = dueInstant(task.due);
		if (!instant) return false;
		const ms = instant.getTime();
		return ms > sinceMs && ms <= nowMs;
	});
}

export function matchesTaskDueFilter(
	due: string | null,
	filter: TaskDueFilter,
	today: string,
	completed = false,
	now: Date = new Date(),
): boolean {
	if (filter === 'all') return true;
	if (!due) return false;
	return filter === 'today'
		? taskDueDateKey(due) === today
		: isTaskDueOverdue(due, today, completed, now);
}
