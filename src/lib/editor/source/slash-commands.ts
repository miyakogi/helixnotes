import type { Completion, CompletionContext, CompletionResult, CompletionSource } from '@codemirror/autocomplete';
import { EditorSelection, type EditorState, type TransactionSpec } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { syntaxTree } from '@codemirror/language';

/**
 * Live Preview's "/" menu: type `/` at the start of a line or after a space to insert Markdown.
 * It stays out of the way: it never opens inside code or mid-word (URLs, "and/or"), only in
 * Edit mode, and closes when nothing matches, leaving the typed text as it is.
 */

export interface SlashCommand {
	id: string;
	/** Catalog key for the visible name; the name is translated by the caller. */
	key: string;
	english: string;
	/** Line prefix that replaces any existing heading/list/quote prefix. */
	line?: string;
	/** Inline wrapper, caret placed between open and close. */
	wrap?: [open: string, close: string];
	/** Block inserted on its own line, with the caret at `caret` (default: the end). */
	block?: string;
	caret?: number;
}

export const SLASH_COMMANDS: readonly SlashCommand[] = [
	{ id: 'h1', key: 'ui.heading_1', english: 'Heading 1', line: '# ' },
	{ id: 'h2', key: 'ui.heading_2', english: 'Heading 2', line: '## ' },
	{ id: 'h3', key: 'ui.heading_3', english: 'Heading 3', line: '### ' },
	{ id: 'bullet', key: 'ui.bullet_list', english: 'Bullet List', line: '- ' },
	{ id: 'numbered', key: 'ui.numbered_list', english: 'Numbered List', line: '1. ' },
	{ id: 'todo', key: 'ui.task_list', english: 'Task List', line: '- [ ] ' },
	{ id: 'quote', key: 'ui.quote', english: 'Quote', line: '> ' },
	{ id: 'bold', key: 'ui.bold', english: 'Bold', wrap: ['**', '**'] },
	{ id: 'italic', key: 'ui.italic', english: 'Italic', wrap: ['*', '*'] },
	{ id: 'strike', key: 'ui.strikethrough', english: 'Strikethrough', wrap: ['~~', '~~'] },
	{ id: 'inlinecode', key: 'ui.inline_code', english: 'Inline Code', wrap: ['`', '`'] },
	{ id: 'link', key: 'ui.link', english: 'Link', wrap: ['[', '](https://)'] },
	{ id: 'code', key: 'ui.code_block', english: 'Code Block', block: '```\n\n```', caret: 4 },
	{ id: 'divider', key: 'ui.horizontal_rule', english: 'Horizontal Rule', block: '---\n' },
	{ id: 'table', key: 'ui.table', english: 'Table', block: '|  |  |\n| --- | --- |\n|  |  |', caret: 2 },
];

const CODE_NODES = new Set(['FencedCode', 'CodeBlock', 'InlineCode', 'CodeText', 'CodeInfo', 'HTMLBlock', 'CommentBlock']);
const BLOCK_PREFIX = /^(\s*)(?:#{1,6}\s+|[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+[.)]\s+|>\s?)?/;

/** The `/query` being typed at the caret, or null when the menu should not open. */
export function slashQuery(state: EditorState, pos = state.selection.main.head): { from: number; query: string } | null {
	if (state.readOnly || !state.selection.main.empty) return null;
	const line = state.doc.lineAt(pos);
	const before = state.sliceDoc(line.from, pos);
	const match = /(?:^|\s)\/([\p{L}\p{N}_-]*)$/u.exec(before);
	if (!match) return null;
	const from = pos - match[1].length - 1;
	for (let node: ReturnType<typeof syntaxTree>['topNode'] | null = syntaxTree(state).resolveInner(from, 1); node; node = node.parent) {
		if (CODE_NODES.has(node.name)) return null;
	}
	return { from, query: match[1] };
}

/** Commands matching the query by id, English name or translated name. */
export function matchSlashCommands(query: string, translate: (key: string) => string = key => key): SlashCommand[] {
	const q = query.toLowerCase();
	const squash = (text: string) => text.toLowerCase().replace(/\s+/g, '');
	const scored = SLASH_COMMANDS.map(command => {
		const names = [squash(command.english), squash(translate(command.key))];
		const score = !q ? 1 : command.id.startsWith(q) ? 3 : names.some(name => name.startsWith(q)) ? 2 : names.some(name => name.includes(q)) ? 1 : 0;
		return { command, score };
	});
	return scored.filter(entry => entry.score > 0).sort((a, b) => b.score - a.score).map(entry => entry.command);
}

/** Replace the typed `/query` (from..to) with the command's Markdown. */
export function applySlashCommand(state: EditorState, from: number, to: number, command: SlashCommand): TransactionSpec {
	const line = state.doc.lineAt(from);
	if (command.wrap) {
		const [open, close] = command.wrap;
		return { changes: { from, to, insert: open + close }, selection: EditorSelection.cursor(from + open.length), userEvent: 'input.complete' };
	}
	// Line text without the typed command and the space that separated it from other text.
	const lead = state.sliceDoc(line.from, from);
	const indent = /^\s*$/.test(lead) ? lead : '';
	const before = indent ? '' : lead.replace(/\s$/, '');
	const after = before ? state.sliceDoc(to, line.to) : state.sliceDoc(to, line.to).replace(/^\s/, '');
	const head = indent + before;
	const tail = (before && after && !/^\s/.test(after) ? ' ' : '') + after;
	if (command.line) {
		const rest = head + tail;
		const prefix = BLOCK_PREFIX.exec(rest)!;
		const insert = prefix[1] + command.line + rest.slice(prefix[0].length);
		const caret = line.from + prefix[1].length + command.line.length + Math.max(0, head.length - prefix[0].length);
		return { changes: { from: line.from, to: line.to, insert }, selection: EditorSelection.cursor(caret), userEvent: 'input.complete' };
	}
	const text = command.block!;
	const caretOffset = command.caret ?? text.length;
	if (!(head + tail).trim()) {
		return { changes: { from: line.from, to: line.to, insert: text }, selection: EditorSelection.cursor(line.from + caretOffset), userEvent: 'input.complete' };
	}
	// Keep the line's other text and put the block on the next line.
	const kept = head + tail;
	const insert = kept + '\n' + text;
	return { changes: { from: line.from, to: line.to, insert }, selection: EditorSelection.cursor(line.from + kept.length + 1 + caretOffset), userEvent: 'input.complete' };
}

export function slashCompletionSource(translate: (key: string) => string = key => key): CompletionSource {
	return (context: CompletionContext): CompletionResult | null => {
		const typed = slashQuery(context.state, context.pos);
		if (!typed) return null;
		const matches = matchSlashCommands(typed.query, translate);
		if (!matches.length) return null;
		const options: Completion[] = matches.map((command, index) => ({
			label: `/${command.id}`,
			detail: translate(command.key),
			boost: -index,
			apply: (view, _completion, from, to) => view.dispatch(applySlashCommand(view.state, from, to, command)),
		}));
		return { from: typed.from, options, filter: false };
	};
}

export const slashCommandTheme = EditorView.theme({
	'.cm-tooltip.cm-tooltip-autocomplete.lp-slash-menu': {
		background: 'var(--bg-primary, #fff)', color: 'var(--text-primary, inherit)', border: '1px solid var(--border-color, #ddd)',
		borderRadius: '8px', boxShadow: 'var(--shadow-md, 0 4px 12px rgb(0 0 0 / 0.12))', padding: '4px',
	},
	// CodeMirror's base theme makes the list monospace and the selection blue; follow the app instead.
	'.cm-tooltip.lp-slash-menu > ul': { maxHeight: '18em', minWidth: '13em', fontFamily: 'var(--editor-prose-font, sans-serif)' },
	'.cm-tooltip.lp-slash-menu > ul > li': { padding: '4px 8px', borderRadius: '5px', lineHeight: '1.5' },
	'.cm-tooltip.lp-slash-menu > ul > li[aria-selected]': {
		background: 'var(--bg-active, color-mix(in srgb, var(--accent, #2a7) 14%, transparent))', color: 'var(--text-primary, inherit)',
	},
	'.cm-tooltip.lp-slash-menu .cm-completionLabel': { fontFamily: 'var(--font-mono, monospace)', fontSize: '0.9em' },
	'.cm-tooltip.lp-slash-menu .cm-completionDetail': { color: 'var(--text-secondary, #777)', fontStyle: 'normal', marginLeft: '1em' },
	'@media (pointer: coarse)': { '.cm-tooltip.lp-slash-menu > ul > li': { padding: '10px 12px' } },
});
