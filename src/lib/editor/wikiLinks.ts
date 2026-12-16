import { TextSelection, type EditorState, type Transaction } from '@tiptap/pm/state';

export type WikiLinkAttributes = {
	title: string;
	path: string;
	aliased: boolean;
};

export interface WikiNoteRef {
	path: string;
	title: string;
}

/**
 * Attributes for a wiki link to `note`. Duplicate titles are qualified with
 * the vault-relative path; an explicit display text becomes an alias and a
 * preserved heading/block anchor is appended to the reference.
 */
export function wikiLinkAttributes(
	note: WikiNoteRef,
	notes: readonly WikiNoteRef[],
	displayText?: string,
	anchor = '',
): { text: string; attrs: WikiLinkAttributes } {
	const relPath = (note.path || '').replace(/\\/g, '/').replace(/\.md$/i, '');
	const lowerTitle = note.title.toLowerCase();
	const duplicate = notes.some((other) =>
		other.path.toLowerCase() !== (note.path || '').toLowerCase()
		&& other.title.toLowerCase() === lowerTitle
	);
	const ref = (duplicate && relPath ? relPath : note.title) + anchor;
	const text = displayText !== undefined && displayText !== '' ? displayText : note.title + anchor;
	return {
		text,
		attrs: { title: ref, path: note.path || '', aliased: text !== ref },
	};
}

/** Raw `[[ref]]` / `[[ref|display]]` form used for copying a wiki link. */
export function wikiLinkMarkup(title: string, text: string, aliased = false): string {
	const ref = title || text;
	const showAlias = aliased || (!!title && text !== title);
	return showAlias ? `[[${ref}|${text}]]` : `[[${ref}]]`;
}


export function replaceWithWikiLink(
	state: EditorState,
	from: number,
	to: number,
	text: string,
	attrs: WikiLinkAttributes
): Transaction {
	const wikiLinkMark = state.schema.marks.wikiLink.create(attrs);
	const textNode = state.schema.text(text, [wikiLinkMark]);
	const transaction = state.tr.replaceWith(from, to, textNode);
	transaction.setSelection(TextSelection.create(transaction.doc, from + text.length));
	transaction.setStoredMarks([]);
	return transaction;
}
