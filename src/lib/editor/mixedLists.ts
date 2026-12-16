import type { Node as ProseMirrorNode, Schema } from '@tiptap/pm/model';
import { TextSelection, type Transaction } from '@tiptap/pm/state';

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
  const $from = doc.resolve(from);
  if ($from.parent.type.name !== 'paragraph' || $from.parentOffset !== 0) return false;
  const itemDepth = $from.depth - 1;
  const listDepth = itemDepth - 1;
  if (itemDepth < 1 || listDepth < 1) return false;
  if ($from.index(itemDepth) !== 0) return false;
  const item = $from.node(itemDepth);
  const list = $from.node(listDepth);
  if (item.type.name !== 'listItem' || list.type.name !== 'bulletList') return false;
  const taskListType = schema.nodes.taskList;
  const taskItemType = schema.nodes.taskItem;
  if (!taskListType || !taskItemType) return false;

  const listPos = $from.before(listDepth);
  let itemIndex = -1;
  let childPos = listPos + 1;
  for (let index = 0; index < list.childCount; index++) {
    const child = list.child(index);
    if (from >= childPos && from < childPos + child.nodeSize) {
      itemIndex = index;
      break;
    }
    childPos += child.nodeSize;
  }
  if (itemIndex < 0) return false;
  const paragraphEnd = $from.end($from.depth);
  if (to > paragraphEnd) return false;

  tr.delete(from, to);
  const updatedList = tr.doc.nodeAt(listPos);
  if (!updatedList || updatedList.type.name !== 'bulletList' || updatedList.childCount <= itemIndex) return false;
  const beforeItems: ProseMirrorNode[] = [];
  const afterItems: ProseMirrorNode[] = [];
  updatedList.forEach((child, _offset, index) => {
    if (index < itemIndex) beforeItems.push(child);
    else if (index > itemIndex) afterItems.push(child);
  });
  const currentItem = updatedList.child(itemIndex);
  const taskItem = taskItemType.create({ ...currentItem.attrs, checked }, currentItem.content, currentItem.marks);
  const taskList = taskListType.create(null, taskItem);
  const beforeList = beforeItems.length
    ? updatedList.type.create(updatedList.attrs, beforeItems, updatedList.marks)
    : null;
  const afterList = afterItems.length
    ? updatedList.type.create(updatedList.attrs, afterItems, updatedList.marks)
    : null;
  const replacement = [...(beforeList ? [beforeList] : []), taskList, ...(afterList ? [afterList] : [])];
  tr.replaceWith(listPos, listPos + updatedList.nodeSize, replacement);
  const taskListPos = listPos + (beforeList ? beforeList.nodeSize : 0);
  const cursor = taskListPos + 3;
  tr.setSelection(TextSelection.create(tr.doc, cursor));
  return true;
}
