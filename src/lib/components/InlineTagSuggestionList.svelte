<script lang="ts">
	import { tick } from 'svelte';
	import { t as ui } from '$lib/i18n';
	import TagLabel from './TagLabel.svelte';

	let {
		items,
		selectedIndex = -1,
		createTag = null,
		onhover = (_index: number) => {},
		onselect = (_tag: string) => {},
		oncreate = () => {},
	}: {
		items: { tag: string; count: number }[];
		selectedIndex?: number;
		createTag?: string | null;
		onhover?: (index: number) => void;
		onselect?: (tag: string) => void;
		oncreate?: () => void;
	} = $props();

	let root = $state<HTMLDivElement>();

	$effect(() => {
		selectedIndex;
		items;
		createTag;
		tick().then(() => {
			root?.querySelector<HTMLElement>('.inline-tag-item.selected')?.scrollIntoView({ block: 'nearest' });
		});
	});
</script>

<div class="inline-tag-suggest" bind:this={root}>
	{#each items as item, i (item.tag)}
		<button
			type="button"
			class="inline-tag-item"
			class:selected={i === selectedIndex}
			onmouseenter={() => onhover(i)}
			onmousedown={(event) => { event.preventDefault(); onselect(item.tag); }}
		>
			<TagLabel name={item.tag} size={12} />
			<span class="inline-tag-count">{item.count}</span>
		</button>
	{/each}
	{#if createTag}
		<button
			type="button"
			class="inline-tag-item inline-tag-create"
			class:selected={selectedIndex === items.length}
			onmouseenter={() => onhover(items.length)}
			onmousedown={(event) => { event.preventDefault(); oncreate(); }}
		>
			<span class="inline-tag-create-icon" aria-hidden="true">+</span>
			<span class="inline-tag-create-label">{$ui("ui.create_tag", { value0: createTag })}</span>
		</button>
	{/if}
</div>

<style>
	.inline-tag-suggest {
		display: flex;
		flex-direction: column;
	}

	.inline-tag-item {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		width: 100%;
		padding: 6px 8px;
		border: none;
		border-radius: 6px;
		background: none;
		color: var(--text-primary);
		font-size: 13px;
		cursor: pointer;
		text-align: left;
	}

	.inline-tag-item:hover,
	.inline-tag-item.selected {
		background: var(--accent-light);
		color: var(--accent);
	}

	.inline-tag-count {
		flex-shrink: 0;
		font-size: 11px;
		color: var(--text-tertiary);
	}

	.inline-tag-create {
		justify-content: flex-start;
		gap: 6px;
		border-top: 1px solid var(--border-color);
		border-radius: 0 0 6px 6px;
		margin-top: 2px;
		padding-top: 8px;
	}

	.inline-tag-create-icon {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		flex-shrink: 0;
		width: 16px;
		height: 16px;
		border: 1px dashed currentColor;
		border-radius: 4px;
		font-size: 12px;
		line-height: 1;
		opacity: 0.8;
	}

	.inline-tag-create-label {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	@media (pointer: coarse) {
		.inline-tag-item {
			padding: 10px 12px;
		}
	}
</style>
