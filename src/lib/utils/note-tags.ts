type TaggedNote = {
  meta: { tags: readonly string[] };
  inline_tags?: readonly string[];
};

/** Frontmatter tags first, then body tags, deduplicated in order. */
export function effectiveTags(
  metaTags: readonly string[] | undefined,
  inlineTags: readonly string[] | undefined
): string[] {
  const seen = new Set<string>();
  const result: string[] = [];
  for (const tag of [...(metaTags ?? []), ...(inlineTags ?? [])]) {
    if (seen.has(tag)) continue;
    seen.add(tag);
    result.push(tag);
  }
  return result;
}

export function noteTags(note: TaggedNote): string[] {
  return effectiveTags(note.meta.tags, note.inline_tags);
}

export function noteHasTag(note: TaggedNote, tag: string): boolean {
  return note.meta.tags.includes(tag) || (note.inline_tags ?? []).includes(tag);
}

export function sameTagSet(left: readonly string[], right: readonly string[]): boolean {
  return left.length === right.length && left.every((tag) => right.includes(tag));
}
