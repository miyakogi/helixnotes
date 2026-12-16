import type { Mark, Node as ProseMirrorNode } from '@tiptap/pm/model';

/** Marks whose text is literal and must be excluded from text-based operations. */
export const LITERAL_MARK_NAMES = ['code', 'wikiLink'] as const;

/** ProseMirror blocks whose text never participates in tag, link, or mention parsing. */
export function isLiteralBlock(node: Pick<ProseMirrorNode, 'type'>): boolean {
  return node.type.spec.code === true || node.type.name === 'codeBlock' || node.type.name === 'mathBlock';
}

export function isLiteralMarkName(
  name: string,
  blockedMarks: readonly string[] = LITERAL_MARK_NAMES,
): boolean {
  return blockedMarks.includes(name);
}

export function isLiteralMark(
  mark: Pick<Mark, 'type'>,
  blockedMarks: readonly string[] = LITERAL_MARK_NAMES,
): boolean {
  return isLiteralMarkName(mark.type.name, blockedMarks);
}
