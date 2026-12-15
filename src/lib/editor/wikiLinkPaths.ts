import type { Mark, MarkType, Node as ProseMirrorNode } from '@tiptap/pm/model';
import { resolveWikiLinkPath, type WikiTitle } from './markdownParser.ts';

export interface WikiLinkPathUpdate {
	from: number;
	to: number;
	previous: Mark;
	mark: Mark;
}

/**
 * Note titles load asynchronously, so the first markdown render can leave
 * wiki-link marks with an empty path (styled as broken links). Once titles
 * are available, collect path updates for those unresolved marks only;
 * existing resolved paths are left untouched.
 */
export function collectUnresolvedWikiLinkPaths(
	doc: ProseMirrorNode,
	markType: MarkType,
	notes: readonly WikiTitle[],
): WikiLinkPathUpdate[] {
	if (!notes.length) return [];
	const updates: WikiLinkPathUpdate[] = [];
	doc.descendants((node, pos) => {
		if (!node.isText) return;
		const previous = markType.isInSet(node.marks);
		if (!previous || previous.attrs.path) return;
		const reference = typeof previous.attrs.title === 'string' && previous.attrs.title
			? previous.attrs.title
			: node.text ?? '';
		const path = resolveWikiLinkPath(reference, notes);
		if (!path) return;
		updates.push({
			from: pos,
			to: pos + node.nodeSize,
			previous,
			mark: markType.create({ ...previous.attrs, path }),
		});
	});
	return updates;
}
