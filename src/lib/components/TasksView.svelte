<script lang="ts">
	import { t as ui, label as uiLabel, locale } from '$lib/i18n';
	import { onMount } from 'svelte';
	import { listen } from '@tauri-apps/api/event';
	import { getTasks } from '$lib/api';
	import { debounce } from '$lib/utils/debounce';
	import { tasksLayout, tasksHideCompleted, tasksOnlyFlagged, tasksSort, appConfig, taskNow } from '$lib/stores/app';
	import { isAndroid, isMobile } from '$lib/platform';
	import type { TaskItem, FileEvent } from '$lib/types';
	import { isCurrentVaultEvent } from '$lib/utils/note-list-updates';
	import { formatLocalDate } from '$lib/utils/time';
	import {
		formatTaskDue,
		isTaskDueOverdue,
		matchesTaskDueFilter,
		moveTaskDueToDate,
		taskDueDateKey,
		taskDueDatePart,
		taskDueSortValue,
		taskDueTimePart,
		type TaskDueFilter,
	} from '$lib/utils/task-filter';
	import { taskTextParts } from '$lib/utils/task-text';

	let { onOpenTask = (_t: TaskItem) => {}, onToggleTask = async (_t: TaskItem) => {}, onSetTaskPriority = async (_t: TaskItem, _p: string | null) => {}, onSetTaskDue = async (_t: TaskItem, _d: string | null) => {}, onSetTaskRecur = async (_t: TaskItem, _r: string | null) => {}, onSetTaskUntil = async (_t: TaskItem, _u: string | null) => {} }: {
		onOpenTask?: (t: TaskItem) => void;
		onToggleTask?: (t: TaskItem) => Promise<void>;
		onSetTaskPriority?: (t: TaskItem, p: string | null) => Promise<void>;
		onSetTaskDue?: (t: TaskItem, d: string | null) => Promise<void>;
		onSetTaskRecur?: (t: TaskItem, r: string | null) => Promise<void>;
		onSetTaskUntil?: (t: TaskItem, u: string | null) => Promise<void>;
	} = $props();

	let tasks = $state<TaskItem[]>([]);
	let loading = $state(true);
	let taskQuery = $state('');
	let unlisten: (() => void) | null = null;
	let disposed = false;
	let fullLoad = 0;
	let revision = 0;
	const noteRevisions = new Map<string, number>();
	let today = $derived(formatLocalDate(new Date($taskNow)));
	let nowDate = $derived(new Date($taskNow));
	let dueFilter = $state<TaskDueFilter>('all');
	let actionError = $state('');
	let actionErrorTimer: ReturnType<typeof setTimeout> | null = null;

	async function load() {
		if (disposed) return;
		const request = ++fullLoad;
		const startedAt = revision;
		try {
			const loaded = await getTasks();
			if (disposed || request !== fullLoad) return;
			// Keep per-note updates/removals that arrived during the full scan.
			const changedPaths = new Set(
				[...noteRevisions].filter(([, changedAt]) => changedAt > startedAt).map(([path]) => path),
			);
			tasks = [
				...loaded.filter((task) => !changedPaths.has(task.note_path)),
				...tasks.filter((task) => changedPaths.has(task.note_path)),
			];
		} catch (e) {
			console.error('Failed to load tasks:', e);
		} finally {
			if (!disposed && request === fullLoad) loading = false;
		}
	}

	async function loadNote(path: string) {
		if (disposed) return;
		const request = ++revision;
		const generation = fullLoad;
		noteRevisions.set(path, request);
		try {
			const loaded = await getTasks(path);
			if (disposed || generation !== fullLoad || noteRevisions.get(path) !== request) return;
			tasks = [...tasks.filter((task) => task.note_path !== path), ...loaded];
		} catch (e) {
			console.error('Failed to refresh note tasks:', e);
		}
	}

	const debouncedLoad = debounce(load, 400);

	function handleFileChange(event: FileEvent) {
		if (disposed || !isCurrentVaultEvent(event, $appConfig?.active_vault ?? null)) return;
		if (event.event_type === 'remove') {
			const isDescendant = (path: string) =>
				path.startsWith(event.path + '/') || path.startsWith(event.path + '\\');
			const removedPaths = new Set([
				event.path,
				...tasks.filter((task) => isDescendant(task.note_path)).map((task) => task.note_path),
				...[...noteRevisions.keys()].filter(isDescendant),
			]);
			for (const path of removedPaths) noteRevisions.set(path, ++revision);
			tasks = tasks.filter((task) => !removedPaths.has(task.note_path));
			if (event.path.endsWith('.md') && removedPaths.size === 1) return;
		} else if (event.note) {
			void loadNote(event.note.path);
			return;
		}
		// Directory/unknown events need the full scan; ordinary note saves do not.
		fullLoad += 1;
		debouncedLoad();
	}

	onMount(() => {
		void load();
		listen<FileEvent>('file-changed', ({ payload }) => handleFileChange(payload)).then((u) => {
			if (disposed) u();
			else unlisten = u;
		});
		return () => {
			disposed = true;
			fullLoad += 1;
			unlisten?.();
			if (actionErrorTimer) clearTimeout(actionErrorTimer);
		};
	});

	const prioRank: Record<string, number> = { high: 0, med: 1, low: 2 };
	function prank(p: string | null) { return p ? (prioRank[p] ?? 3) : 3; }
	// Free-text task filter: matches the task text or its note title (case-insensitive).
	const normalizedTaskQuery = $derived(taskQuery.trim().toLowerCase());
	function matchesQuery(t: TaskItem): boolean {
		if (!normalizedTaskQuery) return true;
		return t.text.toLowerCase().includes(normalizedTaskQuery) || t.note_title.toLowerCase().includes(normalizedTaskQuery);
	}

	const matchingTasks = $derived(tasks.filter((t) =>
		(!$tasksHideCompleted || !t.completed)
		&& (!$tasksOnlyFlagged || !!t.due || !!t.priority)
		&& matchesQuery(t)
		&& matchesTaskDueFilter(t.due, dueFilter, today, t.completed, nowDate)
	));

	const filtered = $derived.by(() => {
		const list = matchingTasks.slice();
		list.sort((a, b) => {
			if (a.completed !== b.completed) return a.completed ? 1 : -1; // done last
			if ($tasksSort === 'priority') {
				const d = prank(a.priority) - prank(b.priority);
				if (d) return d;
			} else if ($tasksSort === 'note') {
				const d = a.note_title.localeCompare(b.note_title);
				if (d) return d;
			} else {
				const ad = taskDueSortValue(a.due);
				const bd = taskDueSortValue(b.due);
				if (ad !== bd) return ad < bd ? -1 : 1;
			}
			return a.text.localeCompare(b.text);
		});
		return list;
	});

	const openCount = $derived(tasks.filter((t) => !t.completed).length);

	function dueClass(due: string | null, completed: boolean): string {
		if (!due || completed) return '';
		if (isTaskDueOverdue(due, today, completed, nowDate)) return 'overdue';
		if (taskDueDateKey(due) === today) return 'duetoday';
		return '';
	}

	function recurTitle(t: TaskItem): string {
		if (!t.recur) return '';
		const key: 'ui.recur_daily' | 'ui.recur_weekly' | 'ui.recur_monthly' | 'ui.recur_yearly' =
			t.recur === 'daily' ? 'ui.recur_daily'
			: t.recur === 'weekly' ? 'ui.recur_weekly'
			: t.recur === 'monthly' ? 'ui.recur_monthly'
			: 'ui.recur_yearly';
		const label = $ui(key);
		return t.until ? `${label} · ${$ui('ui.repeat_until')} ${t.until}` : label;
	}

	function findTask(t: TaskItem): TaskItem {
		return tasks.find((task) => task.note_path === t.note_path && task.line === t.line) ?? t;
	}

	function reportActionError(error: unknown) {
		actionError = error instanceof Error ? error.message : String(error ?? '');
		if (actionErrorTimer) clearTimeout(actionErrorTimer);
		actionErrorTimer = setTimeout(() => { actionError = ''; actionErrorTimer = null; }, 6000);
	}

	async function afterTaskChange(t: TaskItem, action: () => Promise<void>) {
		actionError = '';
		try {
			await action();
			await loadNote(t.note_path);
		} catch (error) {
			console.error('Failed to update task:', error);
			reportActionError(error);
		}
	}

	async function toggle(t: TaskItem) {
		const current = findTask(t);
		await afterTaskChange(current, () => onToggleTask(current));
	}

	let prioMenuFor = $state<string | null>(null);
	let dueMenuFor = $state<string | null>(null);
	const taskKey = (t: TaskItem) => t.note_path + ':' + t.line;

	async function choosePriority(t: TaskItem, p: string | null) {
		prioMenuFor = null;
		const current = findTask(t);
		await afterTaskChange(current, () => onSetTaskPriority(current, p));
	}

	async function chooseDue(t: TaskItem, d: string | null) {
		const current = findTask(t);
		await afterTaskChange(current, () => onSetTaskDue(current, d));
	}

	async function chooseRecur(t: TaskItem, r: string | null) {
		const current = findTask(t);
		await afterTaskChange(current, () => onSetTaskRecur(current, r));
	}

	async function chooseUntil(t: TaskItem, u: string | null) {
		const current = findTask(t);
		await afterTaskChange(current, () => onSetTaskUntil(current, u));
	}

	function dateFromToday(days: number): string {
		const [year, month, day] = today.split('-').map(Number);
		return formatLocalDate(new Date(year, month - 1, day + days));
	}

	function applyQuickDue(t: TaskItem, days: number) {
		const current = findTask(t);
		void chooseDue(current, moveTaskDueToDate(current.due, dateFromToday(days)));
	}

	function applyDueDateChange(t: TaskItem, menu: HTMLElement | null) {
		const current = findTask(t);
		const date = menu?.querySelector<HTMLInputElement>('[data-due-date]')?.value ?? '';
		if (!date) {
			void chooseDue(current, null);
			return;
		}
		const time = menu?.querySelector<HTMLInputElement>('[data-due-time]')?.value ?? '';
		const next = time ? `${date}T${time}` : date;
		if (next !== current.due) void chooseDue(current, next);
	}

	function applyDueTimeChange(t: TaskItem, value: string) {
		const current = findTask(t);
		const date = taskDueDatePart(current.due);
		if (!date) return;
		void chooseDue(current, value ? `${date}T${value}` : date);
	}

	function clearDueTime(t: TaskItem) {
		const current = findTask(t);
		const date = taskDueDatePart(current.due);
		if (date) void chooseDue(current, date);
	}

	function applyUntilChange(t: TaskItem, value: string) {
		const current = findTask(t);
		void chooseUntil(current, value || null);
	}

	function clampMenu(node: HTMLElement) {
		let frame = 0;
		const adjust = () => {
			cancelAnimationFrame(frame);
			frame = requestAnimationFrame(() => {
				node.style.transform = '';
				const rect = node.getBoundingClientRect();
				const scroller = node.closest('.tasks-list, .tasks-cal-pane') as HTMLElement | null;
				const bounds = scroller?.getBoundingClientRect();
				const left = bounds ? bounds.left : 0;
				const top = bounds ? bounds.top : 0;
				const right = bounds ? bounds.right : window.innerWidth;
				const bottom = bounds ? bounds.bottom : window.innerHeight;
				const margin = 8;
				let dx = 0;
				let dy = 0;
				if (rect.right > right - margin) dx = right - margin - rect.right;
				if (rect.left + dx < left + margin) dx = left + margin - rect.left;
				if (rect.bottom > bottom - margin) dy = bottom - margin - rect.bottom;
				if (rect.top + dy < top + margin) dy = top + margin - rect.top;
				if (dx || dy) node.style.transform = `translate(${dx}px, ${dy}px)`;
			});
		};
		const observer = new ResizeObserver(adjust);
		observer.observe(node);
		adjust();
		return { update: adjust, destroy() { observer.disconnect(); cancelAnimationFrame(frame); } };
	}

	// ── Calendar ──
	// Layout persists per-vault (tasksLayout store -> VaultState). Android is always List.
	const viewLayout = $derived(isAndroid ? 'list' : $tasksLayout);
	const calNow = new Date();
	let calMonth = $state(calNow.getMonth());
	let calYear = $state(calNow.getFullYear());
	let selectedDate = $state(formatLocalDate(calNow));

	const calMonthNames = $derived(Array.from({ length: 12 }, (_, month) => new Intl.DateTimeFormat($locale, { month: 'long' }).format(new Date(2024, month, 1))));
	// 0 = Sunday, 1 = Monday (default). Day names + grid offset follow the setting.
	const weekStartsOn = $derived($appConfig?.week_start === 'sunday' ? 0 : 1);
	const DOW = $derived(Array.from({ length: 7 }, (_, day) => new Intl.DateTimeFormat($locale, { weekday: 'short' }).format(new Date(2024, 0, 7 + day))));
	const calDayNames = $derived([...DOW.slice(weekStartsOn), ...DOW.slice(0, weekStartsOn)]);

	const tasksByDate = $derived.by(() => {
		const m = new Map<string, TaskItem[]>();
		for (const t of matchingTasks) {
			const dateKey = taskDueDateKey(t.due);
			if (!dateKey) continue;
			const arr = m.get(dateKey);
			if (arr) arr.push(t);
			else m.set(dateKey, [t]);
		}
		return m;
	});

	const undatedTasks = $derived(matchingTasks.filter((t) => !t.due));

	function byAgenda(a: TaskItem, b: TaskItem) {
		if (a.completed !== b.completed) return a.completed ? 1 : -1;
		const aTime = taskDueTimePart(a.due);
		const bTime = taskDueTimePart(b.due);
		if (!!aTime !== !!bTime) return aTime ? -1 : 1;
		if (aTime && bTime) {
			const timeDiff = taskDueSortValue(a.due) - taskDueSortValue(b.due);
			if (timeDiff) return timeDiff;
		}
		const d = prank(a.priority) - prank(b.priority);
		return d || a.text.localeCompare(b.text);
	}

	const selectedDayTasks = $derived(
		(selectedDate ? (tasksByDate.get(selectedDate) ?? []) : []).slice().sort(byAgenda)
	);

	function calDays() {
		const firstWeekday = (new Date(calYear, calMonth, 1).getDay() - weekStartsOn + 7) % 7;
		const lastDate = new Date(calYear, calMonth + 1, 0).getDate();
		const cells: { day: number; date: string; current: boolean }[] = [];
		for (let i = 0; i < firstWeekday; i++) cells.push({ day: 0, date: '', current: false });
		for (let d = 1; d <= lastDate; d++) {
			const date = `${calYear}-${String(calMonth + 1).padStart(2, '0')}-${String(d).padStart(2, '0')}`;
			cells.push({ day: d, date, current: date === today });
		}
		return cells;
	}

	function calPrev() {
		if (calMonth === 0) { calMonth = 11; calYear -= 1; } else calMonth -= 1;
	}
	function calNext() {
		if (calMonth === 11) { calMonth = 0; calYear += 1; } else calMonth += 1;
	}
	function calToday() {
		const n = new Date();
		calMonth = n.getMonth();
		calYear = n.getFullYear();
		selectedDate = today;
	}

	function agendaTitle(date: string): string {
		if (date === today) return $ui("ui.today");
		const [y, mo, d] = date.split('-').map(Number);
		return new Date(y, mo - 1, d).toLocaleDateString($locale, { weekday: 'short', month: 'short', day: 'numeric' });
	}

	// Drag a task (from the agenda or "No due date") onto a day to (re)schedule it.
	let draggedTask = $state<TaskItem | null>(null);
	let dragOverDate = $state<string | null>(null);

	async function dropOnDay(date: string) {
		const t = draggedTask;
		draggedTask = null;
		dragOverDate = null;
		if (!t) return;
		const nextDue = moveTaskDueToDate(t.due, date);
		if (nextDue === t.due) return;
		const current = findTask(t);
		await afterTaskChange(current, () => onSetTaskDue(current, nextDue));
	}
</script>

<div class="tasks-view" class:mobile={isMobile}>
	{#if prioMenuFor || dueMenuFor}
		<!-- svelte-ignore a11y_consider_explicit_label -->
		<button class="prio-backdrop" onclick={() => { prioMenuFor = null; dueMenuFor = null; }} aria-label={$ui("ui.close_menu")}></button>
	{/if}
	<div class="tasks-controls">
		<input class="tasks-filter" type="text" placeholder={$ui("ui.filter_tasks")} bind:value={taskQuery} onkeydown={(e) => { if (e.key === 'Escape') taskQuery = ''; }} aria-label={$ui("ui.filter_tasks_by_text")} />
		<button class="tasks-ctl" class:active={dueFilter === 'today'} aria-pressed={dueFilter === 'today'} onclick={() => { dueFilter = dueFilter === 'today' ? 'all' : 'today'; if (dueFilter === 'today') calToday(); }} title={$ui("ui.show_tasks_due_today")}>{$ui("ui.today")}</button>
		<button class="tasks-ctl" class:active={dueFilter === 'overdue'} aria-pressed={dueFilter === 'overdue'} onclick={() => { dueFilter = dueFilter === 'overdue' ? 'all' : 'overdue'; }} title={$ui("ui.show_tasks_due_before_today")}>{$ui("ui.overdue")}</button>
		<button class="tasks-ctl" class:active={$tasksHideCompleted} onclick={() => ($tasksHideCompleted = !$tasksHideCompleted)} title={$ui("ui.hide_completed_tasks")}>{$ui("ui.hide_done")}</button>
		<button class="tasks-ctl" class:active={$tasksOnlyFlagged} onclick={() => ($tasksOnlyFlagged = !$tasksOnlyFlagged)} title={$ui("ui.only_show_tasks_with_a_due_date_or_priority")}>{$ui("ui.flagged")}</button>
		{#if !isAndroid}
			<div class="tasks-layout">
				<button class="tasks-ctl" class:active={viewLayout === 'list'} onclick={() => ($tasksLayout = 'list')} title={$ui("ui.list_view")}>{$ui("ui.list")}</button>
				<button class="tasks-ctl" class:active={viewLayout === 'calendar'} onclick={() => ($tasksLayout = 'calendar')} title={$ui("ui.calendar_view")}>{$ui("ui.calendar")}</button>
			</div>
		{/if}
		{#if viewLayout === 'list'}
			<div class="tasks-sort">
				{#each [['due', 'Due'], ['priority', 'Priority'], ['note', 'Note']] as [v, label]}
					<button class="tasks-ctl" class:active={$tasksSort === v} onclick={() => ($tasksSort = v as 'due' | 'priority' | 'note')}>{$ui(v === 'due' ? 'tasks.sort.due' : v === 'priority' ? 'tasks.sort.priority' : 'tasks.sort.note')}</button>
				{/each}
			</div>
		{/if}
	</div>
	{#if actionError}
		<div class="tasks-error" role="alert">{$ui("ui.task_update_failed")}{#if actionError}: {actionError}{/if}</div>
	{/if}

	{#snippet taskRow(t: TaskItem, dragMode: boolean)}
		<!-- svelte-ignore a11y_no_static_element_interactions -->
		<div
			class="task-row"
			class:done={t.completed}
			class:draggable={dragMode}
			draggable={dragMode}
			ondragstart={(e) => { if (!dragMode) return; draggedTask = t; if (e.dataTransfer) { e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', taskKey(t)); } }}
			ondragend={() => { draggedTask = null; dragOverDate = null; }}
		>
			<button class="task-check" class:checked={t.completed} onclick={(e) => { e.stopPropagation(); void toggle(t); }} title={t.completed ? $ui("ui.mark_not_done") : $ui("ui.mark_done")} aria-label={$ui("ui.toggle_done")}></button>
			<div
				class="task-main"
				role="button"
				tabindex="0"
				onclick={() => onOpenTask(t)}
				onkeydown={(e) => {
					if (e.target !== e.currentTarget) return;
					if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); onOpenTask(t); }
				}}
			>
				<div class="task-line">
					<span class="task-prio-wrap">
						<button
							class="task-prio prio-{t.priority ?? 'none'}"
							class:set={!!t.priority}
							title={$ui("ui.set_priority")}
							aria-label={$ui("ui.set_priority")}
							onclick={(e) => { e.stopPropagation(); dueMenuFor = null; prioMenuFor = prioMenuFor === taskKey(t) ? null : taskKey(t); }}
						>{t.priority ?? '!'}</button>
						{#if prioMenuFor === taskKey(t)}
							<div class="prio-menu" role="menu" use:clampMenu>
								<button class="prio-opt prio-high" onclick={(e) => { e.stopPropagation(); void choosePriority(t, 'high'); }}>{$ui("ui.high")}</button>
								<button class="prio-opt prio-med" onclick={(e) => { e.stopPropagation(); void choosePriority(t, 'med'); }}>{$ui("ui.med")}</button>
								<button class="prio-opt prio-low" onclick={(e) => { e.stopPropagation(); void choosePriority(t, 'low'); }}>{$ui("ui.low")}</button>
								<button class="prio-opt prio-clear" onclick={(e) => { e.stopPropagation(); void choosePriority(t, null); }}>{$ui("ui.none")}</button>
							</div>
						{/if}
					</span>
					<span class="task-label">{#each taskTextParts(t.text) as part}{#if part.link}<span class="task-wiki-link">{part.text}</span>{:else}{part.text}{/if}{/each}</span>
					{#if t.recur}
						<span class="task-recur" title={recurTitle(t)} aria-label={recurTitle(t)}>↻</span>
					{/if}
					<span class="task-due-wrap">
						<button
							class="task-due {dueClass(t.due, t.completed)}"
							class:set={!!t.due}
							title={$ui("ui.set_due_date")}
							aria-label={$ui("ui.set_due_date")}
							onclick={(e) => { e.stopPropagation(); prioMenuFor = null; dueMenuFor = dueMenuFor === taskKey(t) ? null : taskKey(t); }}
						>{formatTaskDue(t.due) ?? 'due'}</button>
						{#if dueMenuFor === taskKey(t)}
							<div class="due-menu" role="menu" use:clampMenu>
								<div class="due-quick">
									<button class="due-quick-btn" onclick={(e) => { e.stopPropagation(); applyQuickDue(t, 0); }}>{$ui("ui.today")}</button>
									<button class="due-quick-btn" onclick={(e) => { e.stopPropagation(); applyQuickDue(t, 1); }}>{$ui("ui.tomorrow")}</button>
									<button class="due-quick-btn" onclick={(e) => { e.stopPropagation(); applyQuickDue(t, 7); }}>{$ui("ui.next_week")}</button>
								</div>
								<input
									class="due-input"
									data-due-date
									type="date"
									value={taskDueDatePart(t.due)}
									aria-label={$ui("ui.due_date")}
									title={$ui("ui.due_date")}
									onclick={(e) => e.stopPropagation()}
									onchange={(e) => { e.stopPropagation(); applyDueDateChange(t, e.currentTarget.closest('.due-menu')); }}
								/>
								<input
									class="due-input"
									data-due-time
									type="time"
									value={taskDueTimePart(t.due)}
									disabled={!t.due}
									aria-label={$ui("ui.due_time")}
									title={$ui("ui.due_time")}
									onclick={(e) => e.stopPropagation()}
									onchange={(e) => { e.stopPropagation(); applyDueTimeChange(t, e.currentTarget.value); }}
								/>
								<select
									class="due-input"
									value={t.recur ?? ''}
									aria-label={$ui("ui.recurrence")}
									onclick={(e) => e.stopPropagation()}
									onchange={(e) => { e.stopPropagation(); void chooseRecur(t, e.currentTarget.value || null); }}
								>
									<option value="">{$ui("ui.recur_none")}</option>
									<option value="daily">{$ui("ui.recur_daily")}</option>
									<option value="weekly">{$ui("ui.recur_weekly")}</option>
									<option value="monthly">{$ui("ui.recur_monthly")}</option>
									<option value="yearly">{$ui("ui.recur_yearly")}</option>
								</select>
								{#if t.recur}
									<input
										class="due-input"
										type="date"
										value={t.until ?? ''}
										aria-label={$ui("ui.repeat_until")}
										title={$ui("ui.repeat_until")}
										onclick={(e) => e.stopPropagation()}
										onchange={(e) => { e.stopPropagation(); applyUntilChange(t, e.currentTarget.value); }}
									/>
								{/if}
								<div class="due-actions">
									{#if t.due && taskDueTimePart(t.due)}
										<button class="prio-opt prio-clear" onclick={(e) => { e.stopPropagation(); clearDueTime(t); }}>{$ui("ui.clear_time")}</button>
									{/if}
									{#if t.until}
										<button class="prio-opt prio-clear" aria-label={`${$ui("ui.clear")}: ${$ui("ui.repeat_until")}`} title={`${$ui("ui.clear")}: ${$ui("ui.repeat_until")}`} onclick={(e) => { e.stopPropagation(); applyUntilChange(t, ''); }}>×</button>
									{/if}
									{#if t.due}<button class="prio-opt prio-clear" onclick={(e) => { e.stopPropagation(); void chooseDue(t, null); }}>{$ui("ui.clear")}</button>{/if}
								</div>
							</div>
						{/if}
					</span>
				</div>
				<div class="task-note">{t.note_title}</div>
			</div>
		</div>
	{/snippet}

	{#if loading}
		<div class="tasks-empty">{$ui("ui.loading")}</div>
	{:else if viewLayout === 'calendar'}
		<div class="tasks-cal-pane">
			<div class="cal">
				<div class="cal-nav">
					<button class="cal-nav-btn" onclick={calPrev} title={$ui("ui.previous_month")} aria-label={$ui("ui.previous_month")}>
						<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="15 18 9 12 15 6"/></svg>
					</button>
					<button class="cal-title" onclick={calToday} title={$ui("ui.jump_to_today")}>{$uiLabel(calMonthNames[calMonth])} {calYear}</button>
					<button class="cal-nav-btn" onclick={calNext} title={$ui("ui.next_month")} aria-label={$ui("ui.next_month")}>
						<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="9 18 15 12 9 6"/></svg>
					</button>
				</div>
				<div class="cal-grid">
					{#each calDayNames as name}<div class="cal-head">{name}</div>{/each}
					{#each calDays() as cell}
						{#if cell.day === 0}
							<div class="cal-cell empty"></div>
						{:else}
							{@const cnt = (tasksByDate.get(cell.date) ?? []).length}
							<button
								class="cal-cell"
								class:today={cell.current}
								class:active={cell.date === selectedDate}
								class:has-tasks={cnt > 0}
								class:drop-over={dragOverDate === cell.date}
								onclick={() => (selectedDate = cell.date)}
								ondragover={(e) => { if (draggedTask) { e.preventDefault(); dragOverDate = cell.date; } }}
								ondragleave={() => { if (dragOverDate === cell.date) dragOverDate = null; }}
								ondrop={(e) => { e.preventDefault(); dropOnDay(cell.date); }}
							>
								<span class="cal-day">{cell.day}</span>
								{#if cnt > 0}<span class="cal-count" class:overdue={cell.date < today}>{cnt}</span>{/if}
							</button>
						{/if}
					{/each}
				</div>
			</div>
			<div class="cal-agenda">
				<div class="agenda-section">
					<div class="agenda-head" class:overdue={selectedDate < today}>{agendaTitle(selectedDate)}</div>
					{#if selectedDayTasks.length === 0}
						<div class="tasks-empty-sm">{$ui("ui.nothing_due")}</div>
					{:else}
						{#each selectedDayTasks as t (taskKey(t))}{@render taskRow(t, true)}{/each}
					{/if}
				</div>
				{#if undatedTasks.length}
					<div class="agenda-section">
						<div class="agenda-head">{$ui("ui.no_due_date", { value0: undatedTasks.length })}</div>
						{#each undatedTasks as t (taskKey(t))}{@render taskRow(t, true)}{/each}
					</div>
				{/if}
			</div>
		</div>
	{:else if filtered.length === 0}
		<div class="tasks-empty">
			{#if tasks.length === 0}
				{$ui("ui.no_tasks_add")} <code>- [ ] {$ui('tasks.example')}</code> {$ui("ui.to_any_note")}
			{:else if $tasksHideCompleted && openCount === 0}
				{$ui("ui.all_tasks_are_complete")}
			{:else}
				{$ui("ui.no_tasks_match_these_filters")}
			{/if}
		</div>
	{:else}
		<div class="tasks-list">
			{#each filtered as t (taskKey(t))}{@render taskRow(t, false)}{/each}
		</div>
	{/if}
</div>

<style>
	.tasks-view {
		display: flex;
		flex-direction: column;
		height: 100%;
		overflow: hidden;
	}
	.tasks-controls {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 8px 10px;
		border-bottom: 1px solid var(--border-color);
		flex-wrap: wrap;
		flex-shrink: 0;
	}
	.tasks-sort {
		display: flex;
		gap: 2px;
		margin-left: auto;
	}
	.tasks-layout {
		display: flex;
		gap: 2px;
	}
	.tasks-ctl {
		padding: 3px 8px;
		border: 1px solid var(--border-color);
		border-radius: 5px;
		background: var(--bg-secondary);
		color: var(--text-secondary);
		font-size: 12px;
		cursor: pointer;
	}
	.tasks-ctl.active {
		background: var(--accent);
		color: #fff;
		border-color: var(--accent);
	}
	.tasks-filter {
		width: 150px;
		padding: 3px 8px;
		border: 1px solid var(--border-color);
		border-radius: 5px;
		background: var(--bg-secondary);
		color: var(--text-primary);
		font-size: 12px;
	}
	.tasks-view.mobile .tasks-filter {
		flex-basis: 100%;
		min-height: 44px;
	}
	.tasks-view.mobile .tasks-ctl {
		min-width: 44px;
		min-height: 44px;
	}
	/* Marking a task done is the main action on a phone: widen the tap area without changing how the box looks,
	   staying clear of the priority control that follows it. */
	.tasks-view.mobile .task-check::before {
		content: '';
		position: absolute;
		inset: -16px -6px -16px -16px;
	}
	.tasks-filter::placeholder { color: var(--text-tertiary); }
	.tasks-filter:focus { outline: none; border-color: var(--accent); }
	.tasks-list {
		flex: 1;
		overflow-y: auto;
		padding: 4px 0;
	}
	.tasks-empty {
		padding: 24px 16px;
		color: var(--text-tertiary);
		font-size: 13px;
		text-align: center;
	}
	.task-row {
		display: flex;
		align-items: flex-start;
		gap: 8px;
		padding: 7px 12px;
		border-bottom: 1px solid var(--border-color);
	}
	.task-row:hover {
		background: var(--bg-hover);
	}
	.task-row.draggable { cursor: grab; }
	.task-row.draggable:active { cursor: grabbing; }
	.task-check {
		width: 16px;
		height: 16px;
		margin-top: 2px;
		border: 2px solid var(--border-color);
		border-radius: 4px;
		background: var(--bg-primary);
		cursor: pointer;
		flex-shrink: 0;
		position: relative;
	}
	.task-check:hover {
		border-color: var(--accent);
	}
	.task-check.checked {
		background: var(--accent);
		border-color: var(--accent);
	}
	.task-check.checked::after {
		content: '';
		position: absolute;
		left: 3px;
		top: 0;
		width: 5px;
		height: 9px;
		border: solid #fff;
		border-width: 0 2px 2px 0;
		transform: rotate(45deg);
	}
	.task-main {
		flex: 1;
		min-width: 0;
		cursor: pointer;
	}
	.task-line {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 5px;
		font-size: 13px;
		color: var(--text-primary);
	}
	.task-row.done .task-label {
		text-decoration: line-through;
		color: var(--text-tertiary);
	}
	.task-label {
		word-break: break-word;
	}
	.task-row:not(.done) .task-wiki-link {
		color: var(--accent);
	}
	.task-prio-wrap {
		position: relative;
		display: inline-flex;
		flex-shrink: 0;
	}
	.task-prio {
		font-size: 10px;
		font-weight: 600;
		text-transform: uppercase;
		padding: 1px 5px;
		border-radius: 4px;
		color: #fff;
		border: none;
		cursor: pointer;
		line-height: 1.5;
	}
	.task-prio.prio-none {
		background: transparent;
		color: var(--text-tertiary);
		border: 1px dashed var(--border-color);
		opacity: 0.4;
		transition: opacity 0.1s;
	}
	.task-row:hover .task-prio.prio-none { opacity: 1; }
	.prio-high { background: #ef4444; }
	.prio-med { background: #f59e0b; }
	.prio-low { background: #64748b; }
	.prio-menu {
		position: absolute;
		top: 100%;
		left: 0;
		margin-top: 3px;
		z-index: 51;
		display: flex;
		flex-direction: column;
		min-width: 84px;
		background: var(--bg-primary);
		border: 1px solid var(--border-color);
		border-radius: 6px;
		box-shadow: 0 4px 14px rgba(0, 0, 0, 0.18);
		overflow: hidden;
		padding: 3px;
		gap: 2px;
	}
	.prio-opt {
		text-align: left;
		padding: 4px 8px;
		font-size: 12px;
		border: none;
		border-radius: 4px;
		background: transparent;
		color: var(--text-primary);
		cursor: pointer;
	}
	.prio-opt:hover { background: var(--bg-hover); }
	.prio-opt.prio-high { color: #ef4444; background: transparent; }
	.prio-opt.prio-med { color: #f59e0b; background: transparent; }
	.prio-opt.prio-low { color: #64748b; background: transparent; }
	.prio-opt.prio-high:hover,
	.prio-opt.prio-med:hover,
	.prio-opt.prio-low:hover { background: var(--bg-hover); }
	.prio-opt.prio-clear { color: var(--text-tertiary); }
	.prio-backdrop {
		position: fixed;
		inset: 0;
		z-index: 50;
		background: transparent;
		border: none;
		padding: 0;
		cursor: default;
	}
	.task-due-wrap {
		position: relative;
		display: inline-flex;
		flex-shrink: 0;
	}
	.task-due {
		font-size: 11px;
		padding: 1px 6px;
		border-radius: 4px;
		background: var(--bg-secondary);
		color: var(--text-secondary);
		border: 1px solid var(--border-color);
		cursor: pointer;
		font-family: inherit;
		line-height: 1.5;
	}
	.task-due:not(.set) {
		background: transparent;
		border-style: dashed;
		color: var(--text-tertiary);
		opacity: 0.4;
		transition: opacity 0.1s;
	}
	.task-row:hover .task-due:not(.set) { opacity: 1; }
	.task-due.overdue {
		color: #ef4444;
		border-color: #ef4444;
	}
	.task-due.duetoday {
		color: #f59e0b;
		border-color: #f59e0b;
	}
	.task-recur {
		font-size: 11px;
		color: var(--accent);
		flex-shrink: 0;
		line-height: 1.5;
	}
	.tasks-error {
		margin: 6px 10px 0;
		padding: 6px 8px;
		border: 1px solid #ef4444;
		border-radius: 5px;
		background: color-mix(in srgb, #ef4444 14%, transparent);
		color: #ef4444;
		font-size: 12px;
	}
	.due-menu {
		position: absolute;
		top: 100%;
		left: 0;
		margin-top: 3px;
		z-index: 51;
		display: flex;
		flex-direction: column;
		gap: 4px;
		min-width: 190px;
		background: var(--bg-primary);
		border: 1px solid var(--border-color);
		border-radius: 6px;
		box-shadow: 0 4px 14px rgba(0, 0, 0, 0.18);
		padding: 6px;
	}
	.due-quick {
		display: flex;
		gap: 3px;
	}
	.due-quick-btn {
		flex: 1;
		padding: 3px 5px;
		font-size: 11px;
		font-family: inherit;
		border: 1px solid var(--border-color);
		border-radius: 4px;
		background: var(--bg-secondary);
		color: var(--text-secondary);
		cursor: pointer;
		white-space: nowrap;
	}
	.due-quick-btn:hover { background: var(--bg-hover); color: var(--text-primary); }
	.due-actions {
		display: flex;
		gap: 2px;
		flex-wrap: wrap;
	}
	.due-actions .prio-opt { padding: 3px 6px; }
	.due-input:disabled {
		opacity: 0.45;
		cursor: not-allowed;
	}
	.due-input {
		font-family: inherit;
		font-size: 12px;
		padding: 3px 5px;
		border: 1px solid var(--border-color);
		border-radius: 4px;
		background: var(--bg-secondary);
		color: var(--text-primary);
		color-scheme: light dark;
	}
	.task-note {
		font-size: 11px;
		color: var(--text-tertiary);
		margin-top: 2px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	/* Calendar */
	.tasks-cal-pane {
		flex: 1;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
	}
	.cal {
		padding: 10px 12px;
		border-bottom: 1px solid var(--border-color);
		flex-shrink: 0;
	}
	.cal-nav {
		display: flex;
		align-items: center;
		justify-content: space-between;
		margin-bottom: 8px;
	}
	.cal-nav-btn {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 26px;
		height: 26px;
		border: none;
		border-radius: 5px;
		background: transparent;
		color: var(--text-secondary);
		cursor: pointer;
	}
	.cal-nav-btn:hover { background: var(--bg-hover); }
	.cal-title {
		border: none;
		background: transparent;
		color: var(--text-primary);
		font-size: 13px;
		font-weight: 600;
		cursor: pointer;
		padding: 3px 8px;
		border-radius: 5px;
	}
	.cal-title:hover { background: var(--bg-hover); }
	.cal-grid {
		display: grid;
		grid-template-columns: repeat(7, minmax(0, 1fr));
		gap: 2px;
	}
	.cal-head {
		text-align: center;
		font-size: 10px;
		font-weight: 600;
		color: var(--text-tertiary);
		padding: 2px 0;
	}
	.cal-cell {
		position: relative;
		aspect-ratio: 1;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 1px;
		border: 1px solid transparent;
		border-radius: 6px;
		background: transparent;
		color: var(--text-primary);
		font-size: 12px;
		cursor: pointer;
	}
	.cal-cell.empty { cursor: default; }
	.cal-cell:not(.empty):hover { background: var(--bg-hover); }
	.cal-cell.today { border-color: var(--accent); color: var(--accent); font-weight: 700; }
	.cal-cell.active { background: var(--accent); color: #fff; }
	.cal-cell.drop-over {
		border: 1px dashed var(--accent);
		background: var(--bg-hover);
	}
	.cal-count {
		min-width: 15px;
		height: 15px;
		padding: 0 4px;
		border-radius: 8px;
		background: var(--accent);
		color: #fff;
		font-size: 9px;
		font-weight: 700;
		display: flex;
		align-items: center;
		justify-content: center;
		line-height: 1;
	}
	.cal-count.overdue { background: #ef4444; }
	.cal-cell.active .cal-count { background: rgba(255, 255, 255, 0.3); }
	.cal-agenda {
		flex: 1;
	}
	.agenda-section {
		border-bottom: 1px solid var(--border-color);
		padding-bottom: 4px;
	}
	.agenda-head {
		padding: 8px 12px 4px;
		font-size: 11px;
		font-weight: 700;
		text-transform: uppercase;
		letter-spacing: 0.03em;
		color: var(--text-tertiary);
	}
	.agenda-head.overdue { color: #ef4444; }
	.tasks-empty-sm {
		padding: 6px 12px 10px;
		font-size: 12px;
		color: var(--text-tertiary);
	}
</style>
