import type { Node as ProseMirrorNode } from '@tiptap/pm/model';
import type { BacklinkMention, BacklinkNote } from '$lib/types';
import { isLiteralBlock, isLiteralMark } from '../editor/literalContext.ts';
import { findDocumentMatches, findSourceMatches, replaceableMatches } from '../editor/search.ts';

export interface BacklinkTextMatch {
	from: number;
	to: number;
}

type TextRange = readonly [number, number];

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

function fencedCodeRanges(body: string): TextRange[] {
	const ranges: TextRange[] = [];
	let open: { marker: string; run: number; start: number } | null = null;
	let lineStart = 0;
	while (lineStart < body.length) {
		const newline = body.indexOf('\n', lineStart);
		const lineEnd = newline < 0 ? body.length : newline + 1;
		const line = body.slice(lineStart, lineEnd);
		const trimmed = line.trimStart();
		const marker = trimmed[0];
		if (marker === '`' || marker === '~') {
			let run = 0;
			while (trimmed[run] === marker) run += 1;
			if (run >= 3) {
				if (!open) open = { marker, run, start: lineStart };
				else if (open.marker === marker && run >= open.run) {
					ranges.push([open.start, lineEnd]);
					open = null;
				}
			}
		}
		lineStart = lineEnd;
	}
	if (open) ranges.push([open.start, body.length]);
	return ranges;
}

function inlineCodeRanges(body: string): TextRange[] {
	const ranges: TextRange[] = [];
	let index = 0;
	while (index < body.length) {
		if (body[index] !== '`') {
			index += 1;
			continue;
		}
		const start = index;
		while (index < body.length && body[index] === '`') index += 1;
		const run = index - start;
		let scan = index;
		let closingEnd: number | null = null;
		while (scan < body.length) {
			if (body[scan] === '`') {
				const closeStart = scan;
				while (scan < body.length && body[scan] === '`') scan += 1;
				if (scan - closeStart === run) {
					closingEnd = scan;
					break;
				}
			} else {
				scan += 1;
			}
		}
		if (closingEnd !== null) {
			ranges.push([start, closingEnd]);
			index = closingEnd;
		}
	}
	return ranges;
}

function scanWikiLinkRangesInText(text: string, offset: number, ranges: TextRange[]): void {
	let index = 0;
	while (index + 1 < text.length) {
		if (text[index] === '[' && text[index + 1] === '[') {
			const end = text.indexOf(']]', index + 2);
			if (end < 0) break;
			ranges.push([offset + index, offset + end + 2]);
			index = end + 2;
			continue;
		}
		index += 1;
	}
}

function wikiLinkRanges(body: string): TextRange[] {
	const ranges: TextRange[] = [];
	scanWikiLinkRangesInText(body, 0, ranges);
	return ranges;
}

function overlapsRanges(match: { from: number; to: number }, ranges: readonly TextRange[]): boolean {
	return ranges.some(([start, end]) => match.from < end && match.to > start);
}

function isAsciiWordCharacter(character: string | undefined): boolean {
	if (!character) return false;
	const code = character.charCodeAt(0);
	return (code >= 48 && code <= 57) || (code >= 65 && code <= 90)
		|| (code >= 97 && code <= 122) || code === 95;
}

function respectsTitleBoundaries(linkText: string, before: string, after: string): boolean {
	if (!linkText) return false;
	if (isAsciiWordCharacter(linkText[0]) && isAsciiWordCharacter(before.at(-1))) return false;
	if (isAsciiWordCharacter(linkText[linkText.length - 1]) && isAsciiWordCharacter(after[0])) return false;
	return true;
}

/** Plain-text mentions of `linkText` in an editor body, matching backend exclusions and boundaries. */
export function findSourceUnlinkedBacklinkMatches(text: string, linkText: string): BacklinkTextMatch[] {
	if (!linkText) return [];
	const rawMatches = findSourceMatches(text, linkText, { matchCase: true, wholeWord: false });
	if (!rawMatches.length) return [];
	const matches = replaceableMatches(rawMatches);
	const ranges: TextRange[] = [
		...fencedCodeRanges(text),
		...inlineCodeRanges(text),
		...wikiLinkRanges(text),
	];
	return matches.filter((match) => !overlapsRanges(match, ranges)
		&& respectsTitleBoundaries(
			linkText,
			text.slice(Math.max(0, match.from - 1), match.from),
			text.slice(match.to, match.to + 1),
		));
}

interface RichTextStructure {
	excluded: TextRange[];
	textNodes: TextRange[];
}

function richTextStructure(doc: ProseMirrorNode): RichTextStructure {
	const excluded: TextRange[] = [];
	const textNodes: TextRange[] = [];
	doc.descendants((node, pos) => {
		if (node.isText) textNodes.push([pos, pos + node.nodeSize]);
		const hasExcludedMark = node.marks.some((mark) => isLiteralMark(mark));
		if (isLiteralBlock(node) || hasExcludedMark) {
			excluded.push([pos, pos + node.nodeSize]);
			return false;
		}
		return true;
	});
	doc.descendants((node, pos) => {
		if (!node.isTextblock) return true;
		if (isLiteralBlock(node)) return false;
		let runText = '';
		let runStart = 0;
		const flush = () => {
			if (runText) {
				scanWikiLinkRangesInText(runText, runStart, excluded);
				runText = '';
			}
		};
		node.forEach((child, offset) => {
			if (!child.isText) {
				flush();
				return;
			}
			if (!runText) runStart = pos + 1 + offset;
			runText += child.text;
		});
		flush();
		return false;
	});
	return { excluded, textNodes };
}

function respectsRichTextBoundaries(
	doc: ProseMirrorNode,
	match: BacklinkTextMatch,
	linkText: string,
	textNodes: readonly TextRange[],
): boolean {
	const insideTextNode = (position: number) => textNodes.some(
		([start, end]) => position > start && position < end,
	);
	if (isAsciiWordCharacter(linkText[0]) && insideTextNode(match.from)) {
		const before = doc.textBetween(match.from - 1, match.from, '\n', '\uFFFC');
		if (isAsciiWordCharacter(before.at(-1))) return false;
	}
	if (isAsciiWordCharacter(linkText[linkText.length - 1]) && insideTextNode(match.to)) {
		const after = doc.textBetween(
			match.to,
			Math.min(doc.content.size, match.to + 1),
			'\n',
			'\uFFFC',
		);
		if (isAsciiWordCharacter(after[0])) return false;
	}
	return true;
}

/** Plain-text mentions of `linkText` in a rendered document, matching backend exclusions. */
export function findRichTextUnlinkedBacklinkMatches(
	doc: ProseMirrorNode,
	linkText: string,
): BacklinkTextMatch[] {
	if (!linkText) return [];
	const rawMatches = findDocumentMatches(doc, linkText, { matchCase: true, wholeWord: false });
	if (!rawMatches.length) return [];
	const matches = replaceableMatches(rawMatches);
	const { excluded, textNodes } = richTextStructure(doc);
	return matches.filter((match) => !overlapsRanges(match, excluded)
		&& respectsRichTextBoundaries(doc, match, linkText, textNodes));
}
