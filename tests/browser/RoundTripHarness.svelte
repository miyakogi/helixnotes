<script lang="ts">
	import { tick } from 'svelte';
	import Editor from '../../src/lib/components/Editor.svelte';
	import { selectEditorMode } from '../../src/lib/editor/mode';
	import { activeNote, activeNotePath, appConfig, readOnly } from '../../src/lib/stores/app';
	import type { AppConfig, NoteContent } from '../../src/lib/types';

	const path = '/vault/Note.md';
	const noteFor = (content: string): NoteContent => ({
		path, meta: { id: 'roundtrip-note', title: 'Note', tags: [], pinned: false, created: '', modified: '' },
		content, raw: content, inline_tags: [],
	});
	appConfig.set({ active_vault: '/vault', vaults: [{ path: '/vault', name: 'Test' }],
		enable_wiki_links: false, title_mode: 'input' } as AppConfig);
	activeNote.set(noteFor(''));
	activeNotePath.set(path);
	(window as any).__TAURI_INTERNALS__.convertFileSrc = (file: string) => `asset://localhost/${encodeURIComponent(file)}`;
	(window as any).__TAURI_INTERNALS__.invoke = async (command: string, args: { body?: string }) => {
		if (command === 'save_note') return noteFor(args.body ?? '');
		if (command === 'plugin:event|listen') return 1;
	};

	let editor = $state<Editor>();
	const settle = async () => {
		await tick();
		await new Promise((resolve) => setTimeout(resolve, 50));
	};
	Object.assign(window, { roundTripFixture: {
		ready: () => !!editor,
		/** Opens `content` in the rich editor and returns the Markdown a save would write. */
		rich: async (content: string) => {
			selectEditorMode('rich');
			await settle();
			activeNote.set(noteFor(content));
			editor!.loadNote(path, content);
			await settle();
			readOnly.set(false);
			await settle();
			return editor!.getCurrentBody();
		},
		/** The Markdown a save would write now, after edits made in the page. */
		body: () => editor!.getCurrentBody(),
		/** The Markdown the source view shows after switching to it from the rich editor. */
		source: async () => {
			selectEditorMode('source');
			await settle();
			return editor!.getCurrentBody();
		},
	} });
</script>

<main><Editor bind:this={editor} /></main>

<style>
	:global(body) { margin: 0; font-family: sans-serif; }
	main { height: 100vh; }
</style>
