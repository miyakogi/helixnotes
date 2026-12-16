import { Annotation, Compartment, EditorSelection, EditorState, StateEffect, StateField, Transaction, type ChangeDesc, type Extension, type StateCommand, type TransactionSpec } from '@codemirror/state';
import { Decoration, EditorView, drawSelection, keymap, lineNumbers, placeholder, type DecorationSet } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab, insertNewlineAndIndent, redo, undo } from '@codemirror/commands';
import { acceptCompletion, autocompletion } from '@codemirror/autocomplete';
import { HighlightStyle, indentUnit, syntaxHighlighting, syntaxTree } from '@codemirror/language';
import { deleteMarkupBackward, insertNewlineContinueMarkup, markdown } from '@codemirror/lang-markdown';
import { sourceMarkdownExtensions } from './syntax.ts';
import { livePreview, type LivePreviewOptions } from './live-preview.ts';
import { slashCommandTheme, slashCompletionSource } from './slash-commands.ts';
import { sourceInlineTags, tagCompletionSource } from './inline-tags.ts';
import { tags } from '@lezer/highlight';
import { getSelectionPair } from '../selectionPairs.ts';
import type { NoteSearchMatch } from '../search';

const representationChange = Annotation.define<boolean>();
const activeMatch = StateEffect.define<NoteSearchMatch | null>();
export const sourceSearchDecoration = StateField.define<DecorationSet>({
	create: () => Decoration.none,
	update(value, transaction) {
		value = value.map(transaction.changes);
		for (const effect of transaction.effects) {
			if (effect.is(activeMatch)) {
				const match = effect.value;
				value = match && match.to > match.from
					? Decoration.set([Decoration.mark({ class: 'source-search-current' }).range(match.from, match.to)])
					: Decoration.none;
			}
		}
		return value;
	},
	provide: (field) => EditorView.decorations.from(field),
});

/** Insert just the wrappers, preserving the selected immutable text and its direction. */
export function wrapSourceSelection(state: EditorState, key: string): TransactionSpec | null {
	const close = getSelectionPair(key);
	if (state.readOnly || !close || state.selection.main.empty) return null;
	return {
		...state.changeByRange((range) => range.empty ? { range } : ({
			changes: [{ from: range.from, insert: key }, { from: range.to, insert: close }],
			range: EditorSelection.range(range.anchor + key.length, range.head + key.length),
		})),
		userEvent: 'input.type',
		scrollIntoView: true,
	};
}

export const sourceHardBreak: StateCommand = ({ state, dispatch }) => {
	if (state.readOnly) return false;
	dispatch(state.update(state.replaceSelection('  \n'), { userEvent: 'input.type', scrollIntoView: true }));
	return true;
};

const SOURCE_TAB_SIZE = 4;
const SOURCE_INDENT_UNIT = '    ';

function expandLeadingWhitespace(whitespace: string): string {
	let column = 0;
	let result = '';
	for (const char of whitespace) {
		if (char === '\t') {
			const width = SOURCE_TAB_SIZE - (column % SOURCE_TAB_SIZE);
			result += ' '.repeat(width);
			column += width;
		} else {
			result += char;
			column++;
		}
	}
	return result;
}

/** Mixed tab/space list lines make CodeMirror's Markdown continuation add stray spaces. */
function leadingTabFix(state: EditorState, pos: number): { from: number; length: number; insert: string } | null {
	const line = state.doc.lineAt(pos);
	const leading = /^[ \t]+/.exec(line.text)?.[0] ?? '';
	if (!leading.includes('\t')) return null;
	type TreeNode = { name: string; parent: TreeNode | null };
	let current = syntaxTree(state).resolveInner(pos, -1) as unknown as TreeNode | null;
	let structural = false;
	while (current) {
		if (current.name === 'FencedCode' || current.name === 'CodeBlock') return null;
		if (current.name === 'ListItem' || current.name === 'Blockquote') structural = true;
		current = current.parent;
	}
	if (!structural) return null;
	const insert = expandLeadingWhitespace(leading);
	return insert === leading ? null : { from: line.from, length: leading.length, insert };
}

/** Enter in source mode: continue Markdown lists/blockquotes, normalizing tab-indented lines to spaces. */
export function sourceEnter(view: EditorView): boolean {
	if (view.state.readOnly) return false;
	const selection = view.state.selection;
	if (selection.ranges.length === 1 && selection.main.empty) {
		const fix = leadingTabFix(view.state, selection.main.head);
		if (fix) {
			view.dispatch({
				changes: { from: fix.from, to: fix.from + fix.length, insert: fix.insert },
				annotations: Transaction.addToHistory.of(false),
			});
		}
	}
	if (insertNewlineContinueMarkup(view)) return true;
	return insertNewlineAndIndent(view);
}

const sourceTheme = EditorView.theme({
	'&': { height: '100%', color: 'var(--text-primary)', backgroundColor: 'transparent', fontSize: 'var(--editor-font-size, 14px)' },
	'&.cm-focused': { outline: 'none' },
	'.cm-scroller': { overflow: 'auto', fontFamily: "var(--editor-font-family, 'JetBrains Mono', 'Fira Code', 'Cascadia Code', monospace)", lineHeight: 'var(--editor-line-height, 1.3)' },
	'.cm-content': { padding: '0 0 var(--editor-scroll-past-end, 65vh)', caretColor: 'var(--text-primary)' },
	'.cm-line': { padding: '0 4px' },
	'.cm-gutters': { backgroundColor: 'var(--bg-primary)', color: 'var(--text-secondary)', border: 'none' },
	'.cm-cursor': { borderLeftColor: 'var(--text-primary)' },
	'&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection': { backgroundColor: 'color-mix(in srgb, var(--accent) 25%, transparent)' },
	'.source-search-current': { backgroundColor: 'color-mix(in srgb, var(--accent) 40%, transparent)', outline: '1px solid var(--accent)' },
	'.cm-line .cm-inline-tag, .lp-rendered .cm-inline-tag': {
		color: 'var(--accent)', backgroundColor: 'color-mix(in srgb, var(--accent) 12%, transparent)',
		borderRadius: '3px', padding: '0 1px', cursor: 'pointer',
	},
	'.cm-line .cm-inline-tag:hover': { backgroundColor: 'color-mix(in srgb, var(--accent) 22%, transparent)' },
	'.cm-placeholder': { color: 'var(--text-secondary)' },
});
const sourceSyntax = HighlightStyle.define([
	{ tag: tags.heading, color: 'var(--accent)' },
	{ tag: tags.strong, color: 'var(--bold-color, var(--accent))' },
	{ tag: [tags.link, tags.url], color: 'color-mix(in srgb, var(--accent) 78%, var(--text-primary))' },
	{ tag: tags.emphasis, color: 'var(--italic-color, color-mix(in srgb, var(--accent) 78%, var(--text-primary)))' },
	{ tag: tags.contentSeparator, color: 'var(--hr-color)' },
	{ tag: [tags.processingInstruction, tags.list, tags.meta], color: 'var(--success)' },
	{ tag: [tags.quote, tags.monospace, tags.comment], color: 'var(--text-secondary)' },
]);

export class SourceController {
	private configuration = new Compartment();
	private presentation = new Compartment();
	private preview = false;
	private previewOptions: LivePreviewOptions = {};
	private previewTranslate: (key: string) => string = key => key;
	private readOnly = false;
	private numbers = false;
	private spellcheck = false;
	private placeholderText = 'Start writing...';
	private accessibleLabel = 'Markdown source';
	private extensions: Extension[];
	private onChange: (changes: ChangeDesc, edited: boolean) => void;
	state: EditorState;
	view: EditorView | null = null;

	constructor(onChange: (changes: ChangeDesc, edited: boolean) => void = () => {}, events: {
		paste?: (event: ClipboardEvent) => boolean;
		drop?: (event: DragEvent) => boolean;
		scroll?: () => void;
		openTag?: (tag: string) => void;
		getTags?: () => readonly (readonly [string, number])[];
		createTagLabel?: (tag: string) => string;
	} = {}) {
		this.onChange = onChange;
		const tagsSource = tagCompletionSource(() => events.getTags?.() ?? [], events.createTagLabel);
		const completionSource = (context: Parameters<typeof tagsSource>[0]) => {
			const tagResult = tagsSource(context);
			if (tagResult) return tagResult;
			if (this.preview) return slashCompletionSource(this.previewTranslate)(context);
			return null;
		};
		this.extensions = [
			markdown({ extensions: sourceMarkdownExtensions, addKeymap: false }), history(), drawSelection(), sourceSearchDecoration, sourceInlineTags(),
			autocompletion({
				override: [completionSource], icons: false, closeOnBlur: true, maxRenderedOptions: 20,
				tooltipClass: () => 'lp-slash-menu',
			}),
			slashCommandTheme, sourceTheme,
			syntaxHighlighting(sourceSyntax), indentUnit.of(SOURCE_INDENT_UNIT), EditorState.tabSize.of(SOURCE_TAB_SIZE),
			keymap.of([
				{ key: 'Shift-Enter', run: sourceHardBreak },
				{ key: 'Enter', run: sourceEnter },
				{ key: 'Backspace', run: deleteMarkupBackward },
				{ key: 'Tab', run: acceptCompletion },
				indentWithTab,
				...historyKeymap,
				...defaultKeymap,
			]),
			EditorView.domEventHandlers({
				mousedown: (event) => {
					if (event.button !== 0) return false;
					const target = (event.target as HTMLElement).closest?.('.cm-inline-tag') as HTMLElement | null;
					const tag = target?.getAttribute('data-inline-tag');
					if (!tag || !events.openTag) return false;
					event.preventDefault();
					events.openTag(tag);
					return true;
				},
				keydown: (event, view) => {
					if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return false;
					const transaction = wrapSourceSelection(view.state, event.key);
					if (!transaction) return false;
					view.dispatch(transaction);
					return true;
				},
				paste: (event, view) => !view.state.readOnly && (events.paste?.(event) ?? false),
				drop: (event, view) => !view.state.readOnly && (events.drop?.(event) ?? false),
				scroll: () => { events.scroll?.(); return false; },
			}),
			this.configuration.of(this.settings()), this.presentation.of([]),
		];
		this.state = EditorState.create({ extensions: this.extensions });
	}

	private settings(): Extension[] {
		return [EditorState.readOnly.of(this.readOnly), EditorView.editable.of(!this.readOnly),
			placeholder(this.placeholderText),
			EditorView.contentAttributes.of({ 'aria-label': this.accessibleLabel, tabindex: '0', spellcheck: this.spellcheck ? 'true' : 'false', autocapitalize: 'off' }),
			this.numbers && !this.preview ? lineNumbers() : EditorView.lineWrapping];
	}

	/** Reconfigure presentation only: keep the Text, selection, undo branches and save revision. */
	setLivePreview(enabled: boolean, options: LivePreviewOptions = {}): void {
		if (enabled === this.preview && Object.keys({ ...this.previewOptions, ...options }).every(key =>
			this.previewOptions[key as keyof LivePreviewOptions] === options[key as keyof LivePreviewOptions])) return;
		this.preview = enabled;
		this.previewOptions = options;
		this.previewTranslate = options.translate ?? (key => key);
		this.dispatch({ effects: [
			this.configuration.reconfigure(this.settings()),
			this.presentation.reconfigure(enabled ? livePreview(options) : []),
			...(this.view ? [this.view.scrollSnapshot()] : []),
		] });
	}

	setLabels(placeholderText: string, accessibleLabel: string): void {
		if (placeholderText === this.placeholderText && accessibleLabel === this.accessibleLabel) return;
		this.placeholderText = placeholderText;
		this.accessibleLabel = accessibleLabel;
		this.dispatch({ effects: this.configuration.reconfigure(this.settings()) });
	}

	configure(readOnly: boolean, numbers: boolean): void {
		if (readOnly === this.readOnly && numbers === this.numbers) return;
		this.readOnly = readOnly;
		this.numbers = numbers;
		this.dispatch({ effects: this.configuration.reconfigure(this.settings()) });
	}

	/** The webview's own spell checker; off unless the user turns it on. */
	setSpellcheck(enabled: boolean): void {
		if (enabled === this.spellcheck) return;
		this.spellcheck = enabled;
		this.dispatch({ effects: this.configuration.reconfigure(this.settings()) });
	}

	attach(parent: HTMLElement): () => void {
		const view = new EditorView({
			parent, state: this.state,
			dispatchTransactions: (transactions, current) => {
				current.update(transactions);
				this.state = current.state;
				for (const transaction of transactions) this.changed(transaction);
			},
		});
		this.view = view;
		return () => {
			if (this.view === view) this.view = null;
			view.destroy();
		};
	}

	private changed(transaction: Transaction): void {
		if (transaction.docChanged) this.onChange(transaction.changes, !transaction.annotation(representationChange));
	}

	dispatch(spec: TransactionSpec | Transaction): void {
		const transaction = spec instanceof Transaction ? spec : this.state.update(spec);
		if (this.view) this.view.dispatch(transaction);
		else {
			this.state = transaction.state;
			this.changed(transaction);
		}
	}

	/** New note/mode conversion: drop undo history, never mark dirty or focus. */
	load(content: string): void {
		this.state = EditorState.create({ doc: content, extensions: this.extensions });
		// A fresh state starts with the original compartment; retain live settings.
		this.state = this.state.update({ effects: [this.configuration.reconfigure(this.settings()),
			this.presentation.reconfigure(this.preview ? livePreview(this.previewOptions) : [])] }).state;
		this.view?.setState(this.state);
	}

	replace(content: string, from = 0, to = this.state.doc.length, representationOnly = false): void {
		this.dispatch({ changes: { from, to, insert: content },
			annotations: representationOnly ? [representationChange.of(true), Transaction.addToHistory.of(false)] : undefined,
			userEvent: representationOnly ? undefined : 'input' });
	}

	/** Adopt a disk-side task rewrite without marking dirty or adding an undo step. */
	applySavedTaskChanges(changes: readonly { from: number; to: number; insert: string }[]): void {
		if (!changes.length) return;
		this.dispatch({
			changes: changes.map(({ from, to, insert }) => ({ from, to, insert })),
			annotations: [representationChange.of(true), Transaction.addToHistory.of(false)],
		});
	}

	select(from: number, to = from, scroll = false): void {
		const length = this.state.doc.length;
		this.dispatch({ selection: { anchor: Math.min(from, length), head: Math.min(to, length) },
			effects: scroll ? EditorView.scrollIntoView(Math.min(from, length), { y: 'center' }) : undefined });
	}

	highlight(match: NoteSearchMatch | null, reveal = false): void {
		this.dispatch({ effects: activeMatch.of(match),
			...(match && reveal ? { selection: { anchor: match.from, head: match.to },
				effects: [activeMatch.of(match), EditorView.scrollIntoView(match.from, { y: 'center' })] } : {}) });
	}

	focus(): void { this.view?.focus(); }
	undo(): boolean { return undo({ state: this.state, dispatch: (tr) => this.dispatch(tr) }); }
	redo(): boolean { return redo({ state: this.state, dispatch: (tr) => this.dispatch(tr) }); }
}
