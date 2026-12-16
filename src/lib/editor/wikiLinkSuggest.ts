import { resolveWikiLinkPath } from './markdownParser.ts';

export interface WikiNoteRef {
	path: string;
	title: string;
}

export const WIKI_LINK_SUGGESTION_LIMIT = 12;

export interface ParsedWikiLinkQuery {
	raw: string;
	reference: string;
	hasAlias: boolean;
	display: string;
	title: string;
	anchor: string;
	basename: string;
}

/** Split `[[reference#anchor|display]]` query text into its lookup parts. */
export function parseWikiLinkQuery(raw: string): ParsedWikiLinkQuery {
	const trimmed = raw.trim();
	const pipe = trimmed.indexOf('|');
	const hasAlias = pipe >= 0;
	const reference = (hasAlias ? trimmed.slice(0, pipe) : trimmed).trim();
	const display = hasAlias ? trimmed.slice(pipe + 1).trim() : reference;
	const anchorAt = reference.search(/[#^]/);
	const title = (anchorAt >= 0 ? reference.slice(0, anchorAt) : reference).trim();
	const anchor = anchorAt >= 0 ? reference.slice(anchorAt) : '';
	const basename = (title.includes('/') ? title.slice(title.lastIndexOf('/') + 1) : title).trim();
	return { raw: trimmed, reference, hasAlias, display, title, anchor, basename };
}

function normalizeRelPath(path: string): string {
	return path.replace(/\\/g, '/').replace(/\.md$/i, '').toLowerCase();
}

/** Rank notes for a wiki-link query; exact/prefix title matches win, then path matches. */
export function rankWikiNotes<T extends WikiNoteRef>(
	notes: readonly T[],
	rawQuery: string,
	limit: number = WIKI_LINK_SUGGESTION_LIMIT,
): T[] {
	const query = parseWikiLinkQuery(rawQuery).title.toLowerCase();
	if (!query) return notes.slice(0, limit);
	return notes
		.map((entry, index) => {
			const title = entry.title.toLowerCase();
			let score = title === query ? 0
				: title.startsWith(query) ? 1
				: title.includes(' ' + query) || title.includes('-' + query) ? 2
				: title.includes(query) ? 3 : -1;
			if (score < 0) {
				const path = normalizeRelPath(entry.path);
				if (path === query || path.endsWith('/' + query)) score = 1;
				else if (path.includes(query)) score = 4;
			}
			return { entry, score, index };
		})
		.filter((item) => item.score >= 0)
		.sort((a, b) => a.score - b.score || a.index - b.index)
		.slice(0, limit)
		.map((item) => item.entry);
}

/** Note title to create for query, or null when it is empty or already resolves. */
export function wikiLinkCreateTitleFor(rawQuery: string, notes: readonly WikiNoteRef[]): string | null {
	const parsed = parseWikiLinkQuery(rawQuery);
	if (!parsed.basename) return null;
	const lower = parsed.basename.toLowerCase();
	if (notes.some((entry) => entry.title.toLowerCase() === lower)) return null;
	if (parsed.reference && resolveWikiLinkPath(parsed.reference, notes)) return null;
	return parsed.basename;
}

export function wikiLinkFolderPath(entry: WikiNoteRef): string {
	if (!entry.path) return '';
	const normalized = entry.path.replace(/\\/g, '/');
	const slash = normalized.lastIndexOf('/');
	return slash >= 0 ? normalized.slice(0, slash + 1) : '';
}
