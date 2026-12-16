<script module lang="ts">
	import type { BacklinksData } from '$lib/types';

	const CACHE_TTL = 2000;
	const cache = new Map<string, { at: number; data: BacklinksData }>();
</script>

<script lang="ts">
	import { getBacklinks } from '$lib/api';
	import { t as ui } from '$lib/i18n';
	import type { BacklinkMention, BacklinkNote } from '$lib/types';
	import {
		backlinkMentionKey,
		hiddenBacklinkMentionCount,
		sortBacklinkNotes,
		visibleBacklinkMentions,
	} from '$lib/utils/backlinks';

	let { id, vaultPath, notePath, width, onclose, onnavigate }: {
		id: string;
		vaultPath: string;
		notePath: string;
		width: number;
		onclose: () => void;
		onnavigate: (path: string, title: string, mention?: BacklinkMention) => void;
	} = $props();

	let data = $state<BacklinksData | null>(null);
	let loading = $state(false);
	let error = $state<string | null>(null);
	let requestSeq = 0;
	let expandedNotes = $state<string[]>([]);
	let expandedMentions = $state<string[]>([]);

	const notes = $derived(sortBacklinkNotes(data?.notes ?? []));
	const unlinkedNotes = $derived(sortBacklinkNotes(data?.unlinked_notes ?? []));

	$effect(() => {
		vaultPath;
		notePath;
		expandedNotes = [];
		expandedMentions = [];
		data = null;
		void load(false);
	});

	async function load(force: boolean) {
		const request = ++requestSeq;
		if (!vaultPath || !notePath) {
			data = null;
			loading = false;
			error = null;
			return;
		}
		const key = `${vaultPath}|${notePath}`;
		if (force) cache.delete(key);
		if (!force) {
			const cached = cache.get(key);
			if (cached && Date.now() - cached.at < CACHE_TTL) {
				data = cached.data;
				loading = false;
				error = null;
				return;
			}
		}
		loading = true;
		error = null;
		try {
			const next = await getBacklinks(vaultPath, notePath);
			if (request !== requestSeq) return;
			data = next;
			cache.set(key, { at: Date.now(), data: next });
		} catch (cause) {
			if (request !== requestSeq) return;
			error = String(cause);
		} finally {
			if (request === requestSeq) loading = false;
		}
	}

	export function refresh() {
		cache.clear();
		void load(true);
	}

	function noteExpanded(path: string) {
		return expandedNotes.includes(path);
	}

	function toggleNote(path: string) {
		expandedNotes = noteExpanded(path)
			? expandedNotes.filter((item) => item !== path)
			: [...expandedNotes, path];
	}

	function mentionExpanded(note: BacklinkNote, mention: BacklinkMention) {
		return expandedMentions.includes(backlinkMentionKey(note, mention));
	}

	function toggleMention(note: BacklinkNote, mention: BacklinkMention) {
		const key = backlinkMentionKey(note, mention);
		expandedMentions = expandedMentions.includes(key)
			? expandedMentions.filter((item) => item !== key)
			: [...expandedMentions, key];
	}

	function snippetIsLong(mention: BacklinkMention) {
		return mention.before.length + mention.after.length > 240;
	}
</script>

{#snippet noteCard(note: BacklinkNote)}
	<section class="backlink-note">
		<button
			class="backlink-title"
			type="button"
			onclick={() => onnavigate(note.source_path, note.source_title)}
			title={$ui('ui.backlinks_open_source')}
		>
			{note.source_title}
		</button>
		{#each visibleBacklinkMentions(note, noteExpanded(note.source_path)) as mention}
			<button
				class="backlink-mention"
				type="button"
				onclick={() => onnavigate(note.source_path, note.source_title, mention)}
			>
				<span class="backlink-context" class:clamped={snippetIsLong(mention) && !mentionExpanded(note, mention)}>
					{mention.before}<mark>{mention.link_text}</mark>{mention.after}
				</span>
				<span class="backlink-meta">{$ui('ui.backlinks_line', { value0: mention.line })}</span>
			</button>
			{#if snippetIsLong(mention)}
				<button class="backlink-more" type="button" onclick={() => toggleMention(note, mention)}>
					{mentionExpanded(note, mention) ? $ui('ui.backlinks_show_less') : $ui('ui.backlinks_show_more')}
				</button>
			{/if}
		{/each}
		{#if hiddenBacklinkMentionCount(note) > 0}
			<button class="backlink-more" type="button" onclick={() => toggleNote(note.source_path)}>
				{noteExpanded(note.source_path)
					? $ui('ui.backlinks_show_less')
					: $ui('ui.backlinks_more', { value0: hiddenBacklinkMentionCount(note) })}
			</button>
		{/if}
	</section>
{/snippet}

<aside id={id} class="backlinks-panel" style="width: {width}px" aria-label={$ui('ui.backlinks')} aria-busy={loading}>
	<div class="backlinks-header">
		<h3>{$ui('ui.backlinks')}</h3>
		<div class="backlinks-header-actions">
			<button
				class="backlinks-icon-btn"
				type="button"
				onclick={() => void load(true)}
				title={$ui('ui.retry')}
				aria-label={$ui('ui.retry')}
				disabled={loading}
			>
				<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
					<path d="M21 12a9 9 0 1 1-2.64-6.36" />
					<path d="M21 3v6h-6" />
				</svg>
			</button>
			<button
				class="backlinks-icon-btn"
				type="button"
				onclick={onclose}
				title={$ui('ui.close_backlinks')}
				aria-label={$ui('ui.close_backlinks')}
			>
				<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
					<line x1="18" y1="6" x2="6" y2="18" />
					<line x1="6" y1="6" x2="18" y2="18" />
				</svg>
			</button>
		</div>
	</div>

	{#if error}
		<div class="backlinks-state" role="alert">
			<p>{$ui('ui.backlinks_failed', { error })}</p>
			<button class="backlinks-retry" type="button" onclick={() => void load(true)}>{$ui('ui.retry')}</button>
		</div>
	{:else if loading && !data}
		<div class="backlinks-state">{$ui('ui.backlinks_loading')}</div>
	{:else if notes.length === 0 && unlinkedNotes.length === 0}
		<div class="backlinks-state">{$ui('ui.no_backlinks')}</div>
	{:else}
		<div class="backlinks-list">
			{#if notes.length > 0}
				<div class="backlinks-group">
					{#each notes as note (note.source_path)}
						{@render noteCard(note)}
					{/each}
				</div>
			{/if}
			{#if unlinkedNotes.length > 0}
				<div class="backlinks-group">
					<h4 class="backlinks-section-title">{$ui('ui.unlinked_mentions')}</h4>
					{#each unlinkedNotes as note (note.source_path)}
						{@render noteCard(note)}
					{/each}
				</div>
			{/if}
		</div>
	{/if}
	{#if loading && data}
		<div class="backlinks-loading-bar" aria-hidden="true"></div>
	{/if}
</aside>

<style>
	.backlinks-panel {
		position: relative;
		display: flex;
		flex-direction: column;
		min-height: 0;
		flex-shrink: 0;
		border-left: 1px solid var(--border-light);
		background: var(--bg-secondary);
		overflow: hidden;
		font-size: var(--editor-font-size, 14px);
	}

	.backlinks-header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		padding: 12px 14px;
		border-bottom: 1px solid var(--border-light);
	}

	.backlinks-header h3 {
		font-size: 0.86em;
		font-weight: 600;
		text-transform: uppercase;
		letter-spacing: 0.05em;
		color: var(--text-tertiary);
		margin: 0;
	}

	.backlinks-header-actions {
		display: flex;
		gap: 2px;
	}

	.backlinks-icon-btn {
		background: none;
		border: none;
		color: var(--text-tertiary);
		cursor: pointer;
		padding: 2px;
		border-radius: 4px;
		display: flex;
		align-items: center;
	}

	.backlinks-icon-btn:hover:not(:disabled) {
		background: var(--bg-hover);
		color: var(--text-primary);
	}

	.backlinks-icon-btn:disabled {
		opacity: 0.5;
		cursor: default;
	}

	.backlinks-list {
		flex: 1;
		min-height: 0;
		overflow-y: auto;
		padding: 6px 0 12px;
	}

	.backlinks-section-title {
		margin: 0;
		padding: 8px 14px 2px;
		font-size: 0.76em;
		font-weight: 600;
		text-transform: uppercase;
		letter-spacing: 0.05em;
		color: var(--text-tertiary);
	}

	.backlinks-group + .backlinks-group .backlinks-section-title {
		margin-top: 4px;
		padding-top: 10px;
		border-top: 1px solid var(--border-light);
	}

	.backlink-note {
		border-bottom: 1px solid var(--border-light);
		padding: 4px 0;
	}

	.backlink-note:last-child {
		border-bottom: none;
	}

	.backlink-title {
		display: block;
		width: 100%;
		text-align: left;
		background: none;
		border: none;
		color: var(--text-primary);
		font-weight: 600;
		font-size: 0.93em;
		padding: 6px 14px;
		cursor: pointer;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.backlink-title:hover {
		background: var(--bg-hover);
	}

	.backlink-mention {
		display: block;
		width: 100%;
		text-align: left;
		background: none;
		border: none;
		padding: 6px 14px;
		cursor: pointer;
		color: var(--text-secondary);
	}

	.backlink-mention:hover {
		background: var(--bg-hover);
	}

	.backlink-context {
		display: block;
		white-space: pre-wrap;
		font-size: 0.86em;
		line-height: 1.5;
		overflow-wrap: anywhere;
	}

	.backlink-context.clamped {
		display: -webkit-box;
		-webkit-line-clamp: 3;
		line-clamp: 3;
		-webkit-box-orient: vertical;
		overflow: hidden;
	}

	.backlink-context mark {
		background: var(--accent-light);
		color: var(--text-primary);
		border-radius: 2px;
	}

	.backlink-meta {
		display: block;
		margin-top: 2px;
		font-size: 0.71em;
		color: var(--text-tertiary);
	}

	.backlink-more,
	.backlinks-retry {
		background: none;
		border: none;
		color: var(--accent);
		font-size: 0.79em;
		cursor: pointer;
	}

	.backlink-more {
		display: block;
		padding: 2px 14px 6px;
	}

	.backlink-more:hover,
	.backlinks-retry:hover {
		text-decoration: underline;
	}

	.backlinks-state {
		padding: 16px 14px;
		font-size: 0.93em;
		color: var(--text-tertiary);
		line-height: 1.5;
	}

	.backlinks-state p {
		margin: 0;
	}

	.backlinks-retry {
		margin-top: 8px;
		padding: 0;
	}

	.backlinks-loading-bar {
		position: absolute;
		top: 0;
		left: 0;
		right: 0;
		height: 2px;
		background: linear-gradient(90deg, transparent, var(--accent), transparent);
		animation: backlinks-loading 1s linear infinite;
	}

	@keyframes backlinks-loading {
		from {
			transform: translateX(-100%);
		}
		to {
			transform: translateX(100%);
		}
	}
</style>
