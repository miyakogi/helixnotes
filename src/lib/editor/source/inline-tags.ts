import type { Completion, CompletionContext, CompletionResult, CompletionSource } from '@codemirror/autocomplete';
import { syntaxTree } from '@codemirror/language';
import type { EditorState, Extension } from '@codemirror/state';
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate } from '@codemirror/view';
import {
  findInlineTags,
  formatCapacitiesTag,
  formatCreatedInlineTag,
  formatInlineTag,
  inlineTagPrefixAt,
  newInlineTagCandidate,
  normalizeInlineTagName,
} from '../../utils/inline-tags.ts';

export interface InlineTagCompletionOption {
  label: string;
  tag: string;
  count: number;
  create?: boolean;
}

export interface SourceInlineTagSpan {
  from: number;
  to: number;
  tag: string;
}

const EXCLUDED_NODES = new Set([
  'FencedCode', 'CodeBlock', 'InlineCode', 'CodeText', 'CodeMark', 'CodeInfo',
  'URL', 'HTMLBlock', 'HTMLTag', 'CommentBlock',
]);
const COMPLETION_LIMIT = 8;

function formatCompletionLabel(tag: string, bracketed: boolean, capacities: boolean): string | null {
  if (capacities) return formatCapacitiesTag(tag);
  if (bracketed) return /[\r\n\]]/.test(tag) ? null : `#[${tag}]`;
  return formatInlineTag(tag);
}

export function inlineTagCompletionOptions(
  tags: readonly (readonly [string, number])[],
  query: string,
  bracketed: boolean,
  capacities = false
): InlineTagCompletionOption[] {
  const normalizedQuery = query.trim().toLowerCase();
  const matches: Array<InlineTagCompletionOption & { prefix: boolean; order: number }> = [];
  for (const [rawName, count] of tags) {
    const tag = normalizeInlineTagName(rawName);
    if (!tag) continue;
    const lowerTag = tag.toLowerCase();
    if (!lowerTag.includes(normalizedQuery)) continue;
    const label = formatCompletionLabel(tag, bracketed, capacities);
    if (!label) continue;
    matches.push({ label, tag, count, prefix: lowerTag.startsWith(normalizedQuery), order: matches.length });
  }
  matches.sort((a, b) => Number(b.prefix) - Number(a.prefix) || a.order - b.order);
  const result: InlineTagCompletionOption[] = matches
    .slice(0, COMPLETION_LIMIT)
    .map(({ label, tag, count }) => ({ label, tag, count }));
  const newTag = newInlineTagCandidate(tags, query, bracketed, capacities);
  if (newTag) {
    const label = formatCreatedInlineTag(newTag, bracketed, capacities);
    if (label) result.push({ label, tag: newTag, count: 0, create: true });
  }
  return result;
}

function isInsideUrlToken(lineText: string, index: number): boolean {
  let start = index;
  while (start > 0 && !/[\s<>"'`)\]} ]/.test(lineText[start - 1])) start--;
  const token = lineText.slice(start, index);
  return /^(?:[A-Za-z][A-Za-z0-9+.-]*:\/\/|mailto:|www\.)/i.test(token);
}

function isCodeContext(state: EditorState, pos: number): boolean {
  const tree = syntaxTree(state);
  for (let node: { name: string; parent: typeof node | null } | null = tree.resolveInner(pos, -1); node; node = node.parent) {
    if (EXCLUDED_NODES.has(node.name)) return true;
  }
  return false;
}

export function inlineTagCompletionResult(
  state: EditorState,
  pos: number,
  tags: readonly (readonly [string, number])[]
): { from: number; options: InlineTagCompletionOption[] } | null {
  if (state.readOnly) return null;
  const line = state.doc.lineAt(pos);
  const before = state.sliceDoc(line.from, pos);
  const openWiki = before.lastIndexOf('[[');
  if (openWiki > before.lastIndexOf(']]') && !before.slice(openWiki).startsWith('[[tag/')) return null;
  const prefix = inlineTagPrefixAt(before);
  if (!prefix) return null;
  if (isInsideUrlToken(line.text, prefix.from)) return null;
  if (isCodeContext(state, line.from + prefix.from)) return null;
  const options = inlineTagCompletionOptions(tags, prefix.query, prefix.bracketed, prefix.capacities === true);
  if (!options.length) return null;
  return { from: line.from + prefix.from, options };
}

export function tagCompletionSource(
  getTags: () => readonly (readonly [string, number])[],
  describeCreateTag: (tag: string) => string = (tag) => `Create tag "${tag}"`
): CompletionSource {
  return (context: CompletionContext): CompletionResult | null => {
    const result = inlineTagCompletionResult(context.state, context.pos, getTags());
    if (!result) return null;
    const options: Completion[] = result.options.map((option, index) => ({
      label: option.label,
      detail: option.create ? describeCreateTag(option.tag) : option.count > 1 ? String(option.count) : undefined,
      boost: -index,
    } as Completion));
    return { from: result.from, options, filter: false };
  };
}

function excludedRangesIn(state: EditorState, ranges: readonly { from: number; to: number }[]): Array<{ from: number; to: number }> {
  const excluded: Array<{ from: number; to: number }> = [];
  const tree = syntaxTree(state);
  const addNodeAncestors = (pos: number) => {
    for (let node: { name: string; from: number; to: number; parent: typeof node | null } | null = tree.resolveInner(pos, 1); node; node = node.parent) {
      if (EXCLUDED_NODES.has(node.name)) excluded.push({ from: node.from, to: node.to });
    }
  };
  for (const range of ranges) {
    if (range.to > range.from) addNodeAncestors(range.from);
    tree.iterate({
      from: range.from,
      to: range.to,
      enter(node) {
        if (EXCLUDED_NODES.has(node.name)) {
          excluded.push({ from: node.from, to: node.to });
          return false;
        }
      },
    });
  }
  return excluded;
}

export function sourceInlineTagSpans(
  state: EditorState,
  ranges: readonly { from: number; to: number }[] = [{ from: 0, to: state.doc.length }]
): SourceInlineTagSpan[] {
  const excluded = excludedRangesIn(state, ranges);
  const seenLines = new Set<number>();
  const spans: SourceInlineTagSpan[] = [];
  for (const range of ranges) {
    if (range.to <= range.from) continue;
    const first = state.doc.lineAt(range.from).number;
    const last = state.doc.lineAt(Math.min(range.to, state.doc.length)).number;
    for (let lineNumber = first; lineNumber <= last; lineNumber++) {
      if (seenLines.has(lineNumber)) continue;
      seenLines.add(lineNumber);
      const line = state.doc.line(lineNumber);
      for (const match of findInlineTags(line.text)) {
        const from = line.from + match.from;
        const to = line.from + match.to;
        if (!ranges.some((candidate) => from >= candidate.from && to <= candidate.to)) continue;
        if (excluded.some((candidate) => candidate.from < to && candidate.to > from)) continue;
        spans.push({ from, to, tag: match.tag });
      }
    }
  }
  spans.sort((a, b) => a.from - b.from);
  return spans;
}

function buildDecorations(view: EditorView): DecorationSet {
  return Decoration.set(
    sourceInlineTagSpans(view.state, view.visibleRanges).map((span) =>
      Decoration.mark({
        class: 'cm-inline-tag',
        attributes: { 'data-inline-tag': span.tag },
      }).range(span.from, span.to)
    ),
    true
  );
}

export function sourceInlineTags(): Extension {
  const plugin = ViewPlugin.fromClass(class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = buildDecorations(view);
    }
    update(update: ViewUpdate) {
      if (update.docChanged || update.viewportChanged || update.transactions.some((tr) => tr.reconfigured)) {
        this.decorations = buildDecorations(update.view);
      }
    }
  }, { decorations: (value) => value.decorations });
  return plugin;
}
