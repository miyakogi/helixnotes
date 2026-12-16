import { diffArrays } from 'diff';

export interface SavedTextChange {
	from: number;
	to: number;
	insert: string;
}

const TASK_LINE_RE = /^\s*(?:>\s*)*(?:[-*+]|\d+[.)])\s+\[[ xX]\]\s+/;
const MAX_EDIT_LENGTH = 2000;

function splitLines(text: string): string[] {
	return text.match(/[^\n]*\n|[^\n]+$/g) ?? [];
}

/** Treat a single trailing-newline difference as cosmetic, matching save adoption. */
export function alignTrailingNewline(oldText: string, nextText: string): string {
	const oldNewline = oldText.endsWith('\n');
	const nextNewline = nextText.endsWith('\n');
	if (oldNewline === nextNewline) return nextText;
	if (oldNewline) return nextText + '\n';
	return nextText.endsWith('\n') ? nextText.slice(0, -1) : nextText;
}

/**
 * Return text changes when a saved body differs from the editor body only by
 * added/removed task lines (the recurring-task rewrite). Returns null when the
 * difference cannot be adopted safely and the caller should reload instead.
 */
export function taskRewriteChanges(oldText: string, nextText: string): SavedTextChange[] | null {
	const alignedNext = alignTrailingNewline(oldText, nextText);
	if (oldText === alignedNext) return [];
	const missingFinalNewline = !oldText.endsWith('\n');
	const workingOld = missingFinalNewline ? oldText + '\n' : oldText;
	const workingNext = alignedNext.endsWith('\n') ? alignedNext : alignedNext + '\n';
	const before = splitLines(workingOld);
	const after = splitLines(workingNext);
	const parts = diffArrays(before, after, { maxEditLength: MAX_EDIT_LENGTH });
	if (!parts) return null;

	const changes: SavedTextChange[] = [];
	let oldOffset = 0;
	let pending: SavedTextChange | null = null;
	let pendingRemoved = false;
	let pendingInserted = false;
	const flush = () => {
		if (pending) {
			changes.push(pending);
			pending = null;
		}
		pendingRemoved = false;
		pendingInserted = false;
	};

	for (const part of parts) {
		const text = part.value.join('');
		if (!part.added && !part.removed) {
			flush();
			oldOffset += text.length;
			continue;
		}
		for (const line of part.value) {
			if (!TASK_LINE_RE.test(line)) return null;
		}
		if (part.removed) {
			if (pendingInserted) return null;
			pendingRemoved = true;
			if (!pending) pending = { from: oldOffset, to: oldOffset, insert: '' };
			pending.to = oldOffset + text.length;
			oldOffset += text.length;
		} else {
			if (pendingRemoved) return null;
			pendingInserted = true;
			if (!pending) pending = { from: oldOffset, to: oldOffset, insert: '' };
			pending.insert += text;
		}
	}
	flush();
	if (!missingFinalNewline) return changes;

	// Map offsets from the synthetic trailing newline back to the original text.
	return changes.map((change) => {
		if (change.insert && change.from >= oldText.length) {
			const insert = change.insert.endsWith('\n') ? change.insert.slice(0, -1) : change.insert;
			return { from: oldText.length, to: oldText.length, insert: '\n' + insert };
		}
		if (!change.insert && change.to > oldText.length) {
			return { from: Math.max(0, change.from - 1), to: oldText.length, insert: '' };
		}
		return { from: change.from, to: Math.min(change.to, oldText.length), insert: change.insert };
	});
}
