import type { Node as ProseMirrorNode, Schema } from '@tiptap/pm/model';
import { TextSelection, type EditorState, type Transaction } from '@tiptap/pm/state';
import { liftListItem } from '@tiptap/pm/schema-list';
import { joinPoint } from '@tiptap/pm/transform';
import { InputRule } from '@tiptap/core';

export type MixedListName = 'bulletList' | 'taskList';

export function convertListNode(
  schema: Schema,
  listNode: ProseMirrorNode,
  targetListName: MixedListName,
): ProseMirrorNode | null {
  if (
    (listNode.type.name !== 'bulletList' && listNode.type.name !== 'taskList') ||
    listNode.type.name === targetListName
  ) {
    return null;
  }

  const targetListType = schema.nodes[targetListName];
  const targetItemType = schema.nodes[targetListName === 'taskList' ? 'taskItem' : 'listItem'];
  if (!targetListType || !targetItemType) return null;

  const itemAttrs = targetListName === 'taskList' ? { checked: false } : null;
  const convertedItems = listNode.content.content.map((item) =>
    targetItemType.create(itemAttrs, item.content, item.marks)
  );

  return targetListType.create(null, convertedItems, listNode.marks);
}

type ListItemName = 'listItem' | 'taskItem';

interface ListItemContext {
  $pos: ReturnType<EditorState['doc']['resolve']>;
  itemName: ListItemName;
  item: ProseMirrorNode;
  itemDepth: number;
  itemIndex: number;
  itemPos: number;
  list: ProseMirrorNode;
  listPos: number;
  hasMixedAncestor: boolean;
}

/** Nearest list item around a document position plus its parent list. */
function listItemContextAt(doc: ProseMirrorNode, pos: number): ListItemContext | null {
  const $pos = doc.resolve(pos);
  let itemName: ListItemName | null = null;
  let itemDepth = -1;
  let hasMixedAncestor = false;
  for (let depth = $pos.depth; depth > 0; depth--) {
    const name = $pos.node(depth).type.name;
    if (name !== 'listItem' && name !== 'taskItem') continue;
    if (!itemName) {
      itemName = name;
      itemDepth = depth;
    } else if (name !== itemName) {
      hasMixedAncestor = true;
    }
  }
  if (!itemName) return null;
  const listDepth = itemDepth - 1;
  if (listDepth < 1) return null;
  const list = $pos.node(listDepth);
  const validWrapper = itemName === 'taskItem'
    ? list.type.name === 'taskList'
    : list.type.name === 'bulletList' || list.type.name === 'orderedList';
  if (!validWrapper) return null;
  const listPos = $pos.before(listDepth);
  const itemPos = $pos.before(itemDepth);
  const itemIndex = $pos.index(listDepth);
  if (itemIndex < 0) return null;
  return {
    $pos, itemName, item: $pos.node(itemDepth), itemDepth, itemIndex, itemPos,
    list, listPos, hasMixedAncestor,
  };
}

/** Replace one list item with `replacementList`, splitting plain siblings into their own lists. */
function replaceListItem(
  tr: Transaction,
  listPos: number,
  list: ProseMirrorNode,
  itemIndex: number,
  replacementList: ProseMirrorNode,
): number {
  const beforeItems: ProseMirrorNode[] = [];
  const afterItems: ProseMirrorNode[] = [];
  list.forEach((child, _offset, index) => {
    if (index < itemIndex) beforeItems.push(child);
    else if (index > itemIndex) afterItems.push(child);
  });
  const beforeList = beforeItems.length ? list.type.create(list.attrs, beforeItems, list.marks) : null;
  const afterList = afterItems.length ? list.type.create(list.attrs, afterItems, list.marks) : null;
  const replacement = [...(beforeList ? [beforeList] : []), replacementList, ...(afterList ? [afterList] : [])];
  tr.replaceWith(listPos, listPos + list.nodeSize, replacement);
  return listPos + (beforeList?.nodeSize ?? 0);
}

/**
 * Convert the bullet-list item containing `from..to` (the typed `[ ]` marker) into a task item.
 * Surrounding bullet items stay in their own lists; returns false outside a bullet list item.
 */
export function convertTypedListItemToTask(
  schema: Schema,
  doc: ProseMirrorNode,
  tr: Transaction,
  from: number,
  to: number,
  checked: boolean,
): boolean {
  if (from < 0 || to > doc.content.size || from > to) return false;
  const ctx = listItemContextAt(doc, from);
  if (!ctx || ctx.itemName !== 'listItem' || ctx.list.type.name !== 'bulletList') return false;
  const $from = ctx.$pos;
  if ($from.parent.type.name !== 'paragraph' || $from.parentOffset !== 0) return false;
  if ($from.index(ctx.itemDepth) !== 0 || to > $from.end($from.depth)) return false;
  const taskListType = schema.nodes.taskList;
  const taskItemType = schema.nodes.taskItem;
  if (!taskListType || !taskItemType) return false;

  tr.delete(from, to);
  const updatedList = tr.doc.nodeAt(ctx.listPos);
  if (!updatedList || updatedList.type.name !== 'bulletList' || updatedList.childCount <= ctx.itemIndex) return false;
  const currentItem = updatedList.child(ctx.itemIndex);
  const taskList = taskListType.create(null, taskItemType.create({ checked }, currentItem.content, currentItem.marks));
  const taskListPos = replaceListItem(tr, ctx.listPos, updatedList, ctx.itemIndex, taskList);
  tr.setSelection(TextSelection.create(tr.doc, taskListPos + 3));
  return true;
}

function isEmptyParagraphItem(item: ProseMirrorNode): boolean {
  const firstChild = item.firstChild;
  return item.childCount === 1
    && firstChild !== null
    && firstChild.type.name === 'paragraph'
    && firstChild.childCount === 0;
}

function hasDescendantOfType(node: ProseMirrorNode, typeName: ListItemName): boolean {
  let found = false;
  node.descendants((child) => {
    if (child.type.name === typeName) found = true;
  });
  return found;
}

function joinItemBackward(state: EditorState): Transaction | null {
  try {
    const point = joinPoint(state.doc, state.selection.$from.pos, -1);
    if (point === null || point === undefined) return null;
    const tr = state.tr;
    tr.join(point, 2);
    return tr;
  } catch {
    return null;
  }
}

function liftItem(state: EditorState, itemName: ListItemName): Transaction | null {
  const type = state.schema.nodes[itemName];
  if (!type) return null;
  let lifted: Transaction | null = null;
  liftListItem(type)(state, (tr) => { lifted = tr; });
  return lifted;
}

function taskItemToBullet(state: EditorState, ctx: ListItemContext): Transaction | null {
  const bulletListType = state.schema.nodes.bulletList;
  const listItemType = state.schema.nodes.listItem;
  if (!bulletListType || !listItemType) return null;
  const listItem = listItemType.create(null, ctx.item.content, ctx.item.marks);
  const bulletList = bulletListType.create(null, listItem);
  const tr = state.tr;
  const bulletListPos = replaceListItem(tr, ctx.listPos, ctx.list, ctx.itemIndex, bulletList);
  tr.setSelection(TextSelection.create(tr.doc, bulletListPos + 3));
  return tr;
}

function removeEmptyListItem(state: EditorState, ctx: ListItemContext): Transaction | null {
  let previousTextEnd: number | null = null;
  state.doc.descendants((node, pos) => {
    if (pos >= ctx.listPos) return false;
    if (node.isTextblock) previousTextEnd = pos + node.nodeSize - 1;
    return true;
  });
  if (previousTextEnd === null) return null;
  const tr = state.tr;
  if (ctx.list.childCount === 1) tr.delete(ctx.listPos, ctx.listPos + ctx.list.nodeSize);
  else tr.delete(ctx.itemPos, ctx.itemPos + ctx.item.nodeSize);
  tr.setSelection(TextSelection.create(tr.doc, Math.min(previousTextEnd, tr.doc.content.size)));
  return tr;
}

/**
 * Backspace at the start of a list item when the stock TipTap handler would react to
 * the wrong (outer) list type or merge a task away instead of restoring its bullet.
 */
export function mixedListBackspaceTransaction(state: EditorState): Transaction | null {
  const { selection } = state;
  if (!selection.empty || selection.$from.parentOffset !== 0) return null;
  const ctx = listItemContextAt(state.doc, selection.from);
  if (!ctx) return null;
  if (ctx.itemName === 'taskItem') return taskItemToBullet(state, ctx);
  if (ctx.itemIndex === 0 && isEmptyParagraphItem(ctx.item) && state.doc.resolve(ctx.listPos).nodeBefore) {
    return removeEmptyListItem(state, ctx);
  }
  if (!ctx.hasMixedAncestor) return null;
  if (ctx.itemIndex > 0 && !hasDescendantOfType(ctx.list.child(ctx.itemIndex - 1), 'listItem')) {
    return joinItemBackward(state);
  }
  return liftItem(state, 'listItem');
}

/** Input rule for typing a Markdown task marker at the start of a bullet item. */
export function createTaskListInputRule(): InputRule {
  return new InputRule({
    find: /^[ \t]*\[([ xX]?)\][ \t]$/,
    // Backspace on a converted task should remove the checkbox, not restore the literal marker.
    undoable: false,
    handler: ({ state, range, match }) => {
      convertTypedListItemToTask(
        state.schema,
        state.doc,
        state.tr,
        range.from,
        range.to,
        (match[1] ?? '').toLowerCase() === 'x',
      );
    },
  });
}

/** Type name of the nearest list item ancestor containing the selection. */
export function nearestListItemName(state: EditorState): ListItemName | null {
  return listItemContextAt(state.doc, state.selection.from)?.itemName ?? null;
}
