<script lang="ts">
	import { tick } from 'svelte';
	import Editor from '../../src/lib/components/Editor.svelte';
	import SettingsPanel from '../../src/lib/components/SettingsPanel.svelte';
	import { selectEditorMode, type EditorMode } from '../../src/lib/editor/mode';
	import { activeNote, activeNotePath, appConfig, readOnly, settingsTab, showSettings } from '../../src/lib/stores/app';
	import type { AppConfig, NoteContent } from '../../src/lib/types';

	const params = new URLSearchParams(location.search);
	const mode = params.get('mode') as EditorMode;
	const settings = params.has('settings');
	const content = Array.from({ length: 48 }, (_, index) => `Paragraph ${index + 1}`).join('\n\n');
	const note: NoteContent = {
		path: '/vault/Note.md',
		meta: { id: 'typewriter-note', title: 'Note', tags: [], pinned: false, created: '', modified: '' },
		content, raw: content, inline_tags: [],
	};
	const savedPreference = sessionStorage.getItem('typewriter-scrolling');
	appConfig.set({ active_vault: '/vault', vaults: [{ path: '/vault', name: 'Test' }],
		enable_wiki_links: false, title_mode: 'input',
		...(params.has('enabled') ? { typewriter_scrolling: true } : {}),
		...(savedPreference === null ? {} : { typewriter_scrolling: savedPreference === 'true' }),
	} as AppConfig);
	activeNote.set(note);
	activeNotePath.set(note.path);
	(window as any).__TAURI_INTERNALS__.invoke = async (command: string, args: { body?: string; enabled?: boolean }) => {
		if (command === 'save_note') return { ...note, content: args.body, raw: args.body };
		if (command === 'plugin:event|listen') return 1;
		if (command === 'set_typewriter_scrolling') {
			if (typeof args.enabled !== 'boolean') throw Error('Expected a boolean preference');
			sessionStorage.setItem('typewriter-scrolling', String(args.enabled));
		}
	};
	if (settings) {
		settingsTab.set('editor');
		showSettings.set(true);
	}

	let editor = $state<Editor>();
	let initialized = false;
	$effect(() => {
		if (!editor || initialized) return;
		initialized = true;
		editor.loadNote(note.path, content);
		void tick().then(() => {
			selectEditorMode(mode);
			readOnly.set(false);
		});
	});
</script>

{#if settings}
	<SettingsPanel onBeforeVaultSwitch={async () => true} />
{:else}
	<main><Editor bind:this={editor} /></main>
{/if}

<style>
	:global(body) { margin: 0; font-family: sans-serif; }
	main { height: 100vh; }
</style>
