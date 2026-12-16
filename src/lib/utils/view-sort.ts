import type { SortMode, ViewMode } from "../types";

const SORT_MODES: readonly string[] = ["modified", "title", "created", "custom"];

export function isSortMode(value: unknown): value is SortMode {
  return typeof value === "string" && SORT_MODES.includes(value);
}

// Key a view's saved sort is stored under: one per notebook (vault-relative path) and tag,
// and the view mode itself for the fixed views. Null means the view has no own key.
export function viewSortKey(
  viewMode: ViewMode,
  notebookPath: string | null | undefined,
  tag: string | null | undefined,
): string | null {
  if (viewMode === "notebook") return notebookPath ? `notebook:${notebookPath}` : null;
  if (viewMode === "tag") return tag ? `tag:${tag}` : null;
  return viewMode;
}

// A view without its own saved sort uses the vault-wide sort.
export function resolveViewSort(
  saved: Record<string, SortMode>,
  key: string | null,
  fallback: SortMode,
): SortMode {
  const own = key !== null && Object.hasOwn(saved, key) ? saved[key] : undefined;
  return isSortMode(own) ? own : fallback;
}

// Persisted state is untrusted: keep only entries with a known sort mode.
export function sanitizeViewSorts(raw: unknown): Record<string, SortMode> {
  const result: Record<string, SortMode> = {};
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return result;
  for (const [key, value] of Object.entries(raw)) {
    if (isSortMode(value)) result[key] = value;
  }
  return result;
}
