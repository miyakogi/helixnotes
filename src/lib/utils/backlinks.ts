import type { BacklinkMention, BacklinkNote } from '$lib/types';

export function sortBacklinkNotes(notes: BacklinkNote[]): BacklinkNote[] {
	return [...notes].sort((left, right) => {
		const byTitle = left.source_title.localeCompare(right.source_title, undefined, { sensitivity: 'base' });
		return byTitle !== 0 ? byTitle : left.source_path.localeCompare(right.source_path);
	});
}

export function visibleBacklinkMentions(
	note: BacklinkNote,
	expanded: boolean,
	limit = 3,
): BacklinkMention[] {
	return expanded ? note.mentions : note.mentions.slice(0, limit);
}

export function hiddenBacklinkMentionCount(note: BacklinkNote, limit = 3): number {
	return Math.max(0, note.mentions.length - limit);
}

export function clampBacklinksWidth(width: number): number {
	return Math.max(240, Math.min(600, width));
}

export function resizeBacklinksWidth(width: number, delta: number): number {
	return clampBacklinksWidth(width - delta);
}

export function backlinkMentionKey(note: BacklinkNote, mention: BacklinkMention): string {
	return `${note.source_path}:${mention.line}`;
}

export function findSourceWikiLinkMatches(
	text: string,
	linkText: string,
): { from: number; to: number }[] {
	const results: { from: number; to: number }[] = [];
	let index = 0;
	while (index + 1 < text.length) {
		if (text[index] !== '[' || text[index + 1] !== '[') {
			index += 1;
			continue;
		}
		const contentStart = index + 2;
		const end = text.indexOf(']]', contentStart);
		if (end < 0) break;
		const raw = text.slice(contentStart, end);
		if (raw.startsWith('tag/')) {
			index = end + 2;
			continue;
		}
		const pipe = raw.indexOf('|');
		const reference = (pipe < 0 ? raw : raw.slice(0, pipe)).replace(/\\$/, '').trim();
		let display = pipe < 0 ? raw.trim() : raw.slice(pipe + 1).trim();
		if (!display) display = reference;
		if (display === linkText) {
			if (pipe < 0) {
				const leading = raw.length - raw.trimStart().length;
				const trailing = raw.length - raw.trimEnd().length;
				results.push({ from: contentStart + leading, to: end - trailing });
			} else {
				const displayStart = contentStart + pipe + 1;
				const leading = raw.slice(pipe + 1).length - raw.slice(pipe + 1).trimStart().length;
				const trailing = raw.slice(pipe + 1).length - raw.slice(pipe + 1).trimEnd().length;
				results.push({ from: displayStart + leading, to: end - trailing });
			}
		}
		index = end + 2;
	}
	return results;
}

export function pickBacklinkMatch<T extends {
	from: number;
	to: number;
	beforeText: string;
	afterText: string;
}>(matches: T[], before: string, after: string, preferredIndex = 0): T | null {
	if (!matches.length) return null;
	const normalize = (value: string) => value.replace(/\s+/g, ' ').trim();
	const targetBefore = normalize(before).slice(-40);
	const targetAfter = normalize(after).slice(0, 40);
	let best = matches[0];
	let bestScore = -1;

	for (let index = 0; index < matches.length; index += 1) {
		const candidate = matches[index];
		const candidateBefore = normalize(candidate.beforeText);
		const candidateAfter = normalize(candidate.afterText);
		let score = 0;
		const maxSuffix = Math.min(targetBefore.length, candidateBefore.length, 40);
		for (let length = 1; length <= maxSuffix; length += 1) {
			if (targetBefore.slice(-length) !== candidateBefore.slice(-length)) break;
			score = length;
		}
		const maxPrefix = Math.min(targetAfter.length, candidateAfter.length, 40);
		for (let length = 1; length <= maxPrefix; length += 1) {
			if (targetAfter.slice(0, length) !== candidateAfter.slice(0, length)) break;
			score += 1;
		}
		if (score > bestScore || (score === bestScore && index === preferredIndex)) {
			best = candidate;
			bestScore = score;
		}
	}

	return best;
}
