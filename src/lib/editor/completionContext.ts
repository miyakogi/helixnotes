import type { ResolvedPos } from '@tiptap/pm/model';
import type { EditorState } from '@tiptap/pm/state';

const DEFAULT_BLOCKED_MARKS = ['code', 'wikiLink'] as const;

export interface TextCompletionOptions {
  /** Restrict which textblock parents can host this completion. */
  allowedParents?: readonly string[];
  /** Marks whose text is literal and must not trigger completions. */
  blockedMarks?: readonly string[];
  editable?: boolean;
  composing?: boolean;
}

export interface TextCompletionContext {
  state: EditorState;
  resolvedFrom: ResolvedPos;
  /** Text content of the caret's textblock before the caret; inline atoms are omitted. */
  textBefore: string;
}

function hasBlockedActiveMark(
  state: EditorState,
  resolvedFrom: ResolvedPos,
  blockedMarks: readonly string[],
): boolean {
  const isBlocked = (mark: { type: { name: string } }) => blockedMarks.includes(mark.type.name);
  return (state.storedMarks ?? []).some(isBlocked) || resolvedFrom.marks().some(isBlocked);
}

function inLiteralBlock(resolvedFrom: ResolvedPos): boolean {
  for (let depth = resolvedFrom.depth; depth > 0; depth--) {
    const node = resolvedFrom.node(depth);
    if (node.type.name === 'codeBlock' || node.type.name === 'mathBlock' || node.type.spec.code) return true;
  }
  return false;
}

/**
 * Shared gate for inline completions in the rich-text editor: only an editable,
 * empty selection outside code/math blocks and literal marks can open a menu.
 */
export function textCompletionContext(
  state: EditorState,
  options: TextCompletionOptions = {},
): TextCompletionContext | null {
  const {
    allowedParents,
    blockedMarks = DEFAULT_BLOCKED_MARKS,
    editable = true,
    composing = false,
  } = options;
  if (!editable || composing || !state.selection.empty) return null;
  const resolvedFrom = state.selection.$from;
  const parent = resolvedFrom.parent;
  if (!parent.isTextblock || inLiteralBlock(resolvedFrom)) return null;
  if (allowedParents && !allowedParents.includes(parent.type.name)) return null;
  if (hasBlockedActiveMark(state, resolvedFrom, blockedMarks)) return null;

  let textBefore = '';
  const cursorOffset = resolvedFrom.parentOffset;
  parent.forEach((child, offset) => {
    if (offset >= cursorOffset) return false;
    if (child.isText) {
      textBefore += child.text!.slice(0, Math.min(child.nodeSize, cursorOffset - offset));
    }
  });
  return { state, resolvedFrom, textBefore };
}

/** Whether the matched completion prefix overlaps literal inline marks such as code or a wiki link. */
export function rangeHasBlockedMarks(
  state: EditorState,
  from: number,
  to: number,
  blockedMarks: readonly string[] = DEFAULT_BLOCKED_MARKS,
): boolean {
  if (to <= from) return false;
  for (const name of blockedMarks) {
    const markType = state.schema.marks[name];
    if (markType && state.doc.rangeHasMark(from, to, markType)) return true;
  }
  return false;
}
