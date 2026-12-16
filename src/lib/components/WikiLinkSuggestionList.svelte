<script lang="ts">
	import { tick } from 'svelte';
	import { t as ui } from '$lib/i18n';
	import type { NoteTitleEntry } from '$lib/types';
	import { wikiLinkFolderPath } from '$lib/editor/wikiLinkSuggest';

	let {
		items,
		selectedIndex = -1,
		createTitle = null,
		emptyText = '',
		rootFolderLabel = '',
		onhover = (_index: number) => {},
		onselect = (_entry: NoteTitleEntry) => {},
		oncreate = () => {},
	}: {
		items: NoteTitleEntry[];
		selectedIndex?: number;
		createTitle?: string | null;
		emptyText?: string;
		rootFolderLabel?: string;
		onhover?: (index: number) => void;
		onselect?: (entry: NoteTitleEntry) => void;
		oncreate?: () => void;
	} = $props();

	let root = $state<HTMLDivElement>();

	$effect(() => {
		selectedIndex;
		items;
		createTitle;
		tick().then(() => {
			root?.querySelector<HTMLElement>('.wiki-link-item.selected')?.scrollIntoView({ block: 'nearest' });
		});
	});

	function folderLabel(entry: NoteTitleEntry): string {
		return wikiLinkFolderPath(entry) || rootFolderLabel;
	}
</script>

<div class="wiki-link-suggest" bind:this={root}>
	{#if items.length === 0 && !createTitle}
		{#if emptyText}
			<div class="wiki-link-empty">{emptyText}</div>
		{/if}
	{:else}
		{#each items as entry, i (entry.path || i)}
			<button
				class="wiki-link-item"
				class:selected={i === selectedIndex}
				onmouseenter={() => onhover(i)}
				onmousedown={(e) => { e.preventDefault(); onselect(entry); }}
			>
				<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V9z"/><polyline points="13 2 13 9 20 9"/></svg>
				<span class="wiki-link-title-col">
					<span class="wiki-link-title">{entry.title}</span>
					{#if folderLabel(entry)}
						<span class="wiki-link-folder">{folderLabel(entry)}</span>
					{/if}
				</span>
			</button>
		{/each}
		{#if createTitle}
			<button
				class="wiki-link-item"
				class:selected={selectedIndex === items.length}
				onmouseenter={() => onhover(items.length)}
				onmousedown={(e) => { e.preventDefault(); oncreate(); }}
			>
				<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V9z"/><polyline points="13 2 13 9 20 9"/><path d="M12 12v6M9 15h6"/></svg>
				<span class="wiki-link-title-col">
					<span class="wiki-link-title">{$ui("ui.create_note", { value0: createTitle })}</span>
				</span>
			</button>
		{/if}
	{/if}
</div>

<style>
	.wiki-link-suggest {
		display: flex;
		flex-direction: column;
	}

	.wiki-link-empty {
		padding: 12px 14px;
		font-size: 12px;
		color: var(--text-tertiary);
		text-align: center;
	}

	.wiki-link-item {
		display: flex;
		align-items: center;
		gap: 8px;
		width: 100%;
		padding: 7px 10px;
		border: none;
		border-radius: 6px;
		background: none;
		color: var(--text-primary);
		font-size: 13px;
		cursor: pointer;
		text-align: left;
	}

	.wiki-link-item:hover,
	.wiki-link-item.selected {
		background: var(--accent-light);
		color: var(--accent);
	}

	.wiki-link-item svg {
		flex-shrink: 0;
		color: var(--text-tertiary);
	}

	.wiki-link-item:hover svg,
	.wiki-link-item.selected svg {
		color: var(--accent);
	}

	.wiki-link-title-col {
		display: flex;
		flex-direction: column;
		overflow: hidden;
		min-width: 0;
	}

	.wiki-link-title {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.wiki-link-folder {
		font-size: 11px;
		color: var(--text-tertiary);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
