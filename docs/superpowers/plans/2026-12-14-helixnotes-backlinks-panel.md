# HelixNotes Backlinks Panel Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a right-side Backlinks panel to the personal HelixNotes fork that lists incoming wiki-link mentions with source titles and context snippets, and briefly highlights the linked text after opening a source note.

**Architecture:** A new Rust command reuses the graph scan’s note/link resolution and returns grouped mentions with context. A Svelte panel fetches that command, groups/sorts by source note, and renders plain-text snippets. The panel is a sibling of the existing Outline and Note info panels, with an independently persisted width. Clicking a mention navigates through the existing wiki-link path and then applies a temporary inline decoration at the matched display text.

**Tech Stack:** Rust, Tauri 2, Svelte 5, TypeScript, pnpm, Nix flake.

**Spec:** `docs/superpowers/specs/2026-12-14-helixnotes-backlinks-panel-design.md`

## Global Constraints

- Personal-use fork; do not open an upstream PR.
- Do not add new dependencies.
- Keep graph output and graph-view behavior unchanged.
- Panel width: default `300`, clamp `240..=600`, persisted as `backlinks_width` in `VaultState`, independent from `outline_width`.
- Context: link line plus one line before and after, clipped to 400 characters total for `before + after`.
- Show up to 3 mentions per source note, then “show N more”.
- Frontend cache TTL is 2000 ms; no file watcher; manual refresh and path mutations force a refresh.
- Highlight duration is 2000 ms; never switch to source mode automatically.
- Desktop only; do not render the toggle button or panel on mobile.
- i18n: English and Japanese only; other locales fall back to English.
- Ask the user before running any `git commit` command.

## Review Focus

1. **Duplicate display text in one source note.** The highlight must land on the correct occurrence, not always the first one. Pinned by `backlinks_resolve_alias_heading_path_table_and_occurrence` and the manual highlight check.
2. **Links inside frontmatter, fenced code and inline code.** These must not appear in the panel. Pinned by `backlinks_skip_frontmatter_fenced_and_inline_code`.
3. **Very long context.** `before + after` must stay within 400 characters without dropping the link text, and the UI must clamp/expand without breaking layout. Pinned by `backlinks_collapse_duplicate_links_and_clip_context`.
4. **Rename/move while the panel is open.** The panel must refresh and stop showing stale paths. Pinned by the `refreshBacklinks()` integration and the manual rename check.
5. **Target note outside the vault or deleted.** The command must return an error or empty result; the panel must show an error/empty state instead of crashing. Pinned by `backlinks_reject_note_outside_vault` and the panel error state.

---

### Task 1: Backend scan and `get_backlinks` command

**Files:**
- Modify: `src-tauri/src/commands.rs` (graph section, new `scan_backlinks`, tests)
- Modify: `src-tauri/src/types.rs` (`BacklinksData`, `BacklinkNote`, `BacklinkMention`)
- Modify: `src-tauri/src/lib.rs` (register `commands::get_backlinks`)
- Test: `#[cfg(test)] mod backlink_scan_tests` in `src-tauri/src/commands.rs`

**Interfaces:**
- Consumes: `extract_title_fast`, `operations::helixnotes_dir`, `operations::is_hidden`, `AppState::validate_vault`.
- Produces:
  - `pub async fn get_backlinks(state: State<'_, AppState>, vault_path: String, note_path: String) -> Result<crate::types::BacklinksData, String>`
  - `fn scan_backlinks(vault_path: &str, note_path: &str) -> Result<crate::types::BacklinksData, String>`
  - `struct WikiLinkOccurrence { target: String, display: String, start: usize, end: usize }`
  - `struct ScannedNote { path: String, canonical_path: String, title: String, links: Vec<WikiLinkOccurrence> }`
  - `fn resolve_link_targets(link: &str, title_to_idxs: &HashMap<String, Vec<usize>>, relpath_to_idx: &HashMap<String, usize>) -> Vec<usize>`
  - `BacklinksData { notes: Vec<BacklinkNote> }`
  - `BacklinkNote { source_path, source_title, mentions }`
  - `BacklinkMention { line, before, link_text, after, occurrence }`

- [ ] **Step 1: Write the failing Rust tests**

Add a `backlink_scan_tests` module in `src-tauri/src/commands.rs`:

```rust
#[cfg(test)]
mod backlink_scan_tests {
    use super::scan_backlinks;
    use std::fs;

    fn write(path: &std::path::Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    #[test]
    fn backlinks_resolve_alias_heading_path_table_and_occurrence() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(&vault.join("folder/Target.md"), "---\ntitle: Folder Target\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\n---\nBefore line\nSee [[Target|alias]] and [[folder/Target#Heading|folder alias]] here.\n| [[Target\\|cell]] |\nAfter line\n",
        );
        write(
            &vault.join("Dup.md"),
            "---\ntitle: Dup\n---\n[[Target|same]]\nmiddle\n[[Target|same]]\n",
        );

        let data = scan_backlinks(vault.to_str().unwrap(), vault.join("Target.md").to_str().unwrap()).unwrap();
        let source = data.notes.iter().find(|n| n.source_title == "Source").unwrap();
        assert_eq!(source.mentions.len(), 2);
        assert_eq!(source.mentions[0].line, 5);
        assert_eq!(source.mentions[0].link_text, "alias");
        assert_eq!(source.mentions[0].occurrence, 0);
        assert!(source.mentions[0].before.contains("Before line"));
        assert!(source.mentions[0].after.contains("here."));
        assert_eq!(source.mentions[1].line, 6);
        assert_eq!(source.mentions[1].link_text, "cell");

        let dup = data.notes.iter().find(|n| n.source_title == "Dup").unwrap();
        assert_eq!(dup.mentions.iter().map(|m| m.occurrence).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn backlinks_skip_frontmatter_fenced_and_inline_code() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\nrelated: \"[[Target]]\"\n---\n```\n[[Target]]\n```\nInline `[[Target]]` here.\nVisible [[Target]] here.\n",
        );

        let data = scan_backlinks(vault.to_str().unwrap(), vault.join("Target.md").to_str().unwrap()).unwrap();
        assert_eq!(data.notes.len(), 1);
        assert_eq!(data.notes[0].mentions.len(), 1);
        assert_eq!(data.notes[0].mentions[0].line, 9);
    }

    #[test]
    fn backlinks_collapse_duplicate_links_and_clip_context() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        let long_before = "x".repeat(500);
        let long_after = "y".repeat(500);
        write(
            &vault.join("Source.md"),
            &format!("---\ntitle: Source\n---\n{long_before} [[Target]] [[Target]] {long_after}\n"),
        );

        let data = scan_backlinks(vault.to_str().unwrap(), vault.join("Target.md").to_str().unwrap()).unwrap();
        let mention = &data.notes[0].mentions[0];
        assert_eq!(data.notes[0].mentions.len(), 1);
        assert!(mention.before.len() + mention.after.len() <= 400);
        assert_eq!(mention.link_text, "Target");
    }

    #[test]
    fn backlinks_reject_note_outside_vault() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        let outside = parent.path().join("outside.md");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(&outside, "---\ntitle: Outside\n---\n");

        assert!(scan_backlinks(vault.to_str().unwrap(), outside.to_str().unwrap()).is_err());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --manifest-path src-tauri/Cargo.toml -p helixnotes backlink_scan_tests`
Expected: compile error because `scan_backlinks` and the backlink types do not exist.

- [ ] **Step 3: Refactor link extraction and note scanning**

In `src-tauri/src/commands.rs`:

- Add `WikiLinkOccurrence` and `ScannedNote` near the graph code.
- Replace the body of `extract_wiki_links` with a call to a new `extract_wiki_link_occurrences(body) -> Vec<WikiLinkOccurrence>`; keep `extract_wiki_links` returning only lowercased targets so graph behavior is unchanged.
- Extract the parallel walk/read/title pass from `scan_graph_data` into `scan_vault_notes(vault_path) -> Result<Vec<ScannedNote>, String>`.
- Add `resolve_link_targets` with the existing three resolution branches: vault-relative path, exact title, and last path segment fallback.
- Change `scan_graph_data` to use `scan_vault_notes` and `resolve_link_targets`; keep edge de-duplication and `bidirectional` marking exactly as today.

The occurrence parser must preserve the current behavior for:

- `[[Target|Alias]]` → target `target`, display `Alias`
- `[[Target#Heading]]` → target `target`, display `Target#Heading`
- `[[folder/Target]]` → target `folder/target`
- `[[Target\|cell]]` → target `target`, display `cell`

- [ ] **Step 4: Add the backlink types and `scan_backlinks`**

In `src-tauri/src/types.rs`:

```rust
#[derive(Debug, Clone, Serialize)]
pub struct BacklinksData {
    pub notes: Vec<BacklinkNote>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BacklinkNote {
    pub source_path: String,
    pub source_title: String,
    pub mentions: Vec<BacklinkMention>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BacklinkMention {
    pub line: usize,
    pub before: String,
    pub link_text: String,
    pub after: String,
    pub occurrence: usize,
}
```

In `src-tauri/src/commands.rs`, implement `scan_backlinks`:

1. Call `scan_vault_notes`.
2. Canonicalize `note_path`, verify it is inside the vault, and find its index.
3. For each source note, resolve its occurrences and keep those whose target list contains the target index.
4. Skip self-links.
5. Skip occurrences inside frontmatter, fenced code blocks, and inline code spans.
6. Build context: previous line + text before the link; text after the link + next line; clip the combined `before + after` to 400 characters while keeping the link text.
7. Assign `line` (1-based) and `occurrence` (0-based rank among same-display wiki links after frontmatter/code exclusion, before target filtering and per-line dedup). Amended after code review so the backend rank and the editor’s wiki-link-only candidates share one universe.
8. Collapse mentions with the same source line.
9. Sort notes by `source_title` case-insensitively, then by `source_path`.

Add the command wrapper:

```rust
#[tauri::command]
pub async fn get_backlinks(
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
) -> Result<crate::types::BacklinksData, String> {
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || scan_backlinks(&vault_path, &note_path))
        .await
        .map_err(|error| error.to_string())?
}
```

Register `commands::get_backlinks` in `src-tauri/src/lib.rs` next to `commands::get_graph_data`.

- [ ] **Step 5: Run the targeted and graph tests**

Run: `cargo test --manifest-path src-tauri/Cargo.toml -p helixnotes backlink_scan_tests`
Expected: 4 tests pass.

Run: `cargo test --manifest-path src-tauri/Cargo.toml -p helixnotes graph_scan_tests`
Expected: existing graph test passes unchanged.

Run: `cargo fmt --manifest-path src-tauri/Cargo.toml --all --check`
Expected: no diff.

- [ ] **Step 6: Commit**

Ask the user for approval, then:

```bash
git add src-tauri/src/commands.rs src-tauri/src/types.rs src-tauri/src/lib.rs
git commit -m "feat: add backlinks scan command"
```

---

### Task 2: Persist an independent backlinks width

**Files:**
- Modify: `src-tauri/src/types.rs`
- Modify: `src/lib/types.ts`
- Modify: `src/lib/stores/app.ts`
- Modify: `src/lib/components/AppLayout.svelte`
- Test: `src-tauri/src/types.rs` unit test

**Interfaces:**
- Produces: `default_backlinks_width() -> f64` (300.0), `VaultState.backlinks_width`, TS `backlinksWidth` writable, `VaultState.backlinks_width?: number`, `clampBacklinksWidth` in Task 3.

- [ ] **Step 1: Write the failing Rust test**

Add in `src-tauri/src/types.rs` tests:

```rust
#[test]
fn vault_state_defaults_and_missing_backlinks_width() {
    assert_eq!(VaultState::default().backlinks_width, 300.0);
    let mut value = serde_json::to_value(VaultState::default()).unwrap();
    value.as_object_mut().unwrap().remove("backlinks_width");
    let parsed: VaultState = serde_json::from_value(value).unwrap();
    assert_eq!(parsed.backlinks_width, 300.0);
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml -p helixnotes vault_state_defaults_and_missing_backlinks_width`
Expected: compile error because `backlinks_width` does not exist.

- [ ] **Step 3: Add the Rust field and TS plumbing**

In `src-tauri/src/types.rs`:

```rust
fn default_backlinks_width() -> f64 {
    300.0
}
```

Add to `VaultState` after `outline_width`:

```rust
#[serde(default = "default_backlinks_width")]
pub backlinks_width: f64,
```

Add `backlinks_width: default_backlinks_width()` to `VaultState::default()`.

In `src/lib/types.ts`, add to `VaultState`:

```ts
backlinks_width?: number;
```

In `src/lib/stores/app.ts`:

```ts
export const backlinksWidth = writable(300);
```

Add `backlinksWidth` to the `vaultState` derived array and return `backlinks_width: $backlinksWidth`.

In `src/lib/components/AppLayout.svelte`:

- Import `backlinksWidth` from `$lib/stores/app`.
- In `persistVaultState`, add `backlinks_width: $backlinksWidth`.
- When loading state, add:

```ts
if (typeof state.backlinks_width === 'number' && Number.isFinite(state.backlinks_width)) {
    $backlinksWidth = Math.max(240, Math.min(600, state.backlinks_width));
}
```

- Add `$backlinksWidth;` to the persistence `$effect` that currently tracks `$outlineWidth`.

- [ ] **Step 4: Run the tests and type check**

Run: `cargo test --manifest-path src-tauri/Cargo.toml -p helixnotes vault_state_defaults_and_missing_backlinks_width`
Expected: PASS.

Run: `pnpm check`
Expected: no errors.

- [ ] **Step 5: Commit**

Ask the user for approval, then:

```bash
git add src-tauri/src/types.rs src/lib/types.ts src/lib/stores/app.ts src/lib/components/AppLayout.svelte
git commit -m "feat: persist backlinks panel width"
```

---

### Task 3: TypeScript types, API wrapper and pure helpers

**Files:**
- Modify: `src/lib/types.ts`
- Modify: `src/lib/api.ts`
- Create: `src/lib/utils/backlinks.ts`
- Test: `src/lib/utils/backlinks.test.mjs`

**Interfaces:**
- Consumes: `BacklinksData` from Task 1.
- Produces:
  - `getBacklinks(vaultPath: string, notePath: string): Promise<BacklinksData>`
  - `sortBacklinkNotes(notes: BacklinkNote[]): BacklinkNote[]`
  - `visibleBacklinkMentions(note: BacklinkNote, expanded: boolean, limit?: number): BacklinkMention[]`
  - `hiddenBacklinkMentionCount(note: BacklinkNote, limit?: number): number`
  - `clampBacklinksWidth(width: number): number`
  - `backlinkMentionKey(note: BacklinkNote, mention: BacklinkMention): string`
  - `pickBacklinkMatch<T extends { from: number; to: number; beforeText: string; afterText: string }>(matches: T[], before: string, after: string): T | null`

- [ ] **Step 1: Write the failing node tests**

Create `src/lib/utils/backlinks.test.mjs`:

```js
import assert from 'node:assert/strict';
import test from 'node:test';

const {
  sortBacklinkNotes,
  visibleBacklinkMentions,
  hiddenBacklinkMentionCount,
  clampBacklinksWidth,
  backlinkMentionKey,
  pickBacklinkMatch,
} = await import(new URL('./backlinks.ts', import.meta.url));

const mention = (line) => ({
  line,
  before: 'before ',
  link_text: 'Target',
  after: ' after',
  occurrence: line - 1,
});

test('sorts notes by title case-insensitively, then path', () => {
  const notes = [
    { source_path: 'z.md', source_title: 'Zeta', mentions: [] },
    { source_path: 'b.md', source_title: 'alpha', mentions: [] },
    { source_path: 'a.md', source_title: 'Alpha', mentions: [] },
  ];
  assert.deepEqual(sortBacklinkNotes(notes).map((n) => n.source_path), ['a.md', 'b.md', 'z.md']);
});

test('shows three mentions by default and all when expanded', () => {
  const note = { source_path: 'a.md', source_title: 'A', mentions: [1, 2, 3, 4, 5].map(mention) };
  assert.deepEqual(visibleBacklinkMentions(note, false).map((m) => m.line), [1, 2, 3]);
  assert.deepEqual(visibleBacklinkMentions(note, true).map((m) => m.line), [1, 2, 3, 4, 5]);
  assert.equal(hiddenBacklinkMentionCount(note), 2);
});

test('clamps the backlinks width to 240..600', () => {
  assert.equal(clampBacklinksWidth(100), 240);
  assert.equal(clampBacklinksWidth(300), 300);
  assert.equal(clampBacklinksWidth(900), 600);
});

test('builds a stable mention key', () => {
  const note = { source_path: 'a.md', source_title: 'A', mentions: [] };
  assert.equal(backlinkMentionKey(note, mention(7)), 'a.md:7');
});

test('picks the match whose surrounding context fits best', () => {
  const candidates = [
    { from: 1, to: 2, beforeText: 'first alpha', afterText: 'omega end' },
    { from: 3, to: 4, beforeText: 'see the', afterText: 'here now' },
  ];
  assert.equal(pickBacklinkMatch(candidates, 'please see the', 'here now')?.from, 3);
  assert.equal(pickBacklinkMatch(candidates, 'unrelated', 'unrelated')?.from, 1);
});
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `node --test src/lib/utils/backlinks.test.mjs`
Expected: module-not-found error for `./backlinks.ts`.

- [ ] **Step 3: Implement types, API and helpers**

In `src/lib/types.ts`:

```ts
export interface BacklinkMention {
  line: number;
  before: string;
  link_text: string;
  after: string;
  occurrence: number;
}

export interface BacklinkNote {
  source_path: string;
  source_title: string;
  mentions: BacklinkMention[];
}

export interface BacklinksData {
  notes: BacklinkNote[];
}
```

In `src/lib/api.ts`:

```ts
export async function getBacklinks(vaultPath: string, notePath: string): Promise<BacklinksData> {
  return invoke('get_backlinks', { vaultPath, notePath });
}
```

Import `BacklinksData` in `api.ts`.

In `src/lib/utils/backlinks.ts`, implement the six helper functions with the behavior asserted by the tests. `pickBacklinkMatch` normalizes whitespace, compares the last 40 characters of `before` with each candidate’s `beforeText` suffix and the first 40 characters of `after` with each candidate’s `afterText` prefix, and returns the highest-scoring candidate; ties keep document order. When every score is zero, return the first candidate.

- [ ] **Step 4: Run the test and type check**

Run: `node --test src/lib/utils/backlinks.test.mjs`
Expected: 4 tests pass.

Run: `pnpm check`
Expected: no errors.

- [ ] **Step 5: Commit**

Ask the user for approval, then:

```bash
git add src/lib/types.ts src/lib/api.ts src/lib/utils/backlinks.ts src/lib/utils/backlinks.test.mjs
git commit -m "feat: add backlinks client helpers"
```

---

### Task 4: Backlinks panel component and i18n

**Files:**
- Create: `src/lib/components/BacklinksPanel.svelte`
- Modify: `src/lib/i18n/locales/en.json`
- Modify: `src/lib/i18n/locales/ja.json`

**Interfaces:**
- Consumes: `getBacklinks`, `BacklinksData`, helpers from Task 3, `ResizeHandle` styles handled by the parent.
- Produces:
  - Props: `vaultPath`, `notePath`, `width`, `onclose`, `onnavigate`
  - Exported `refresh(): void`

- [ ] **Step 1: Add the i18n keys**

Add to `src/lib/i18n/locales/en.json`:

```json
"ui.backlinks": "Backlinks",
"ui.close_backlinks": "Close backlinks",
"ui.resize_backlinks": "Resize backlinks",
"ui.no_backlinks": "No backlinks yet.",
"ui.backlinks_loading": "Loading backlinks...",
"ui.backlinks_failed": "Could not load backlinks: {error}",
"ui.backlinks_more": "Show {value0} more",
"ui.backlinks_show_less": "Show less",
"ui.backlinks_line": "Line {value0}",
"ui.backlink_not_found": "Could not locate the linked text in the rendered note.",
"ui.backlinks_open_source": "Open source note"
```

Add the Japanese equivalents to `ja.json`:

```json
"ui.backlinks": "バックリンク",
"ui.close_backlinks": "バックリンクを閉じる",
"ui.resize_backlinks": "バックリンクのサイズを変更",
"ui.no_backlinks": "バックリンクはまだありません。",
"ui.backlinks_loading": "バックリンクを読み込み中...",
"ui.backlinks_failed": "バックリンクを読み込めませんでした: {error}",
"ui.backlinks_more": "他 {value0} 件を表示",
"ui.backlinks_show_less": "表示を減らす",
"ui.backlinks_line": "{value0} 行目",
"ui.backlink_not_found": "表示中のノート内でリンク先のテキストを見つけられませんでした。",
"ui.backlinks_open_source": "リンク元のノートを開く"
```

- [ ] **Step 2: Create `BacklinksPanel.svelte`**

Implement:

- `$props()` with `vaultPath: string`, `notePath: string`, `width: number`, `onclose: () => void`, `onnavigate: (path: string, title: string, mention?: BacklinkMention) => void`.
- Module-level cache `Map<string, { at: number; data: BacklinksData }>` with 2000 ms TTL.
- State: `data`, `loading`, `error`, `requestSeq`, `expandedNotes`, `expandedMentions`.
- `$effect` that clears expansion state and calls `load(false)` when `vaultPath` or `notePath` changes.
- `export function refresh() { void load(true); }`.
- `load(force)` checks the cache unless forced, increments `requestSeq`, ignores stale responses, sets `loading`/`error`/`data`.
- Header: title, refresh button, close button.
- Empty, loading and error states using the new keys; error includes a retry button using `ui.retry`.
- Grouped list: title button calls `onnavigate(source_path, source_title)`; each mention card calls `onnavigate(source_path, source_title, mention)`.
- Snippet: `before`, highlighted `link_text`, `after`; plain text only; `white-space: pre-wrap`.
- Per-mention clamp after 3 lines and a “more/less” toggle when `before.length + after.length > 240`.
- Per-note expansion: 3 visible mentions; “Show N more” / “Show less” using `visibleBacklinkMentions` and `hiddenBacklinkMentionCount`.
- Sort with `sortBacklinkNotes(data.notes)` and key expanded mentions with `backlinkMentionKey(note, mention)`.
- Root element: `<aside class="backlinks-panel" style="width: {width}px">` with `display:flex; flex-direction:column; min-height:0; border-left:1px solid var(--border-light); background:var(--bg-secondary)`.
- List scrolls independently; header stays fixed.

- [ ] **Step 3: Run the type check and build**

Run: `pnpm check`
Expected: no errors.

Run: `pnpm build`
Expected: success.

- [ ] **Step 4: Commit**

Ask the user for approval, then:

```bash
git add src/lib/components/BacklinksPanel.svelte src/lib/i18n/locales/en.json src/lib/i18n/locales/ja.json
git commit -m "feat: add backlinks panel component"
```

---

### Task 5: Editor integration and highlight-on-open

**Files:**
- Modify: `src/lib/components/Editor.svelte`
- Modify: `src/lib/components/AppLayout.svelte`
- Test: manual checklist below

**Interfaces:**
- Consumes: `BacklinksPanel`, `backlinksWidth`, existing `navigateToWikiLink`, `findDocumentMatches`, `targetRevealPluginKey`, `Decoration`, `DecorationSet`.
- Produces:
  - `refreshBacklinks(): void` exported from `Editor.svelte`
  - `navigateToBacklink(path, title, mention?)`
  - `backlinks-target-reveal` decoration class

- [ ] **Step 1: Add state and imports**

In `Editor.svelte`:

```ts
import BacklinksPanel from './BacklinksPanel.svelte';
import { backlinksWidth } from '$lib/stores/app';
import { clampBacklinksWidth, pickBacklinkMatch } from '$lib/utils/backlinks';
import type { BacklinkMention } from '$lib/types';

const backlinksPanelId = `${componentId}-backlinks`;
let showBacklinks = $state(false);
let backlinksPanel = $state<BacklinksPanel>();
let backlinkRevealRequest = 0;
let backlinkRevealTimer: ReturnType<typeof setTimeout> | null = null;
```

Add `backlinksWidth` to the `$lib/stores/app` import list at the top of the file.

- [ ] **Step 2: Add the toggle, resize and refresh functions**

```ts
function toggleBacklinksPanel() {
    if (showBacklinks) {
        showBacklinks = false;
        return;
    }
    showBacklinks = true;
    tick().then(() => backlinksPanel?.refresh());
}

function closeBacklinks() {
    showBacklinks = false;
}

function handleBacklinksResize(delta: number) {
    $backlinksWidth = clampBacklinksWidth($backlinksWidth + delta);
}

export function refreshBacklinks() {
    backlinksPanel?.refresh();
}
```

- [ ] **Step 3: Add the highlight functions**

Add a helper that clears the temporary timer and dispatches an empty decoration set:

```ts
function clearBacklinkReveal() {
    if (backlinkRevealTimer) clearTimeout(backlinkRevealTimer);
    backlinkRevealTimer = null;
    if (editor && !editor.isDestroyed) {
        editor.view.dispatch(editor.state.tr.setMeta(targetRevealPluginKey, DecorationSet.empty));
    }
}
```

Add `clearBacklinkReveal()` to the existing `clearTargetReveal()` function.

Add:

```ts
function revealBacklinkText(mention: BacklinkMention): boolean {
    if (!editor || editor.isDestroyed || $sourceMode) return false;
    const matches = findDocumentMatches(editor.state.doc, mention.link_text, { matchCase: true, wholeWord: false });
    if (!matches.length) {
        searchRevealNotice = uiText('ui.backlink_not_found');
        window.setTimeout(() => {
            if (searchRevealNotice === uiText('ui.backlink_not_found')) searchRevealNotice = '';
        }, 4000);
        return false;
    }
    const candidates = matches.map((match) => ({
        ...match,
        beforeText: editor!.state.doc.textBetween(Math.max(0, match.from - 80), match.from, '\n'),
        afterText: editor!.state.doc.textBetween(match.to, Math.min(editor!.state.doc.content.size, match.to + 80), '\n'),
    }));
    const match = pickBacklinkMatch(candidates, mention.before, mention.after)
        ?? candidates[mention.occurrence]
        ?? candidates[0];
    const decorations = DecorationSet.create(editor.state.doc, [
        Decoration.inline(match.from, match.to, { class: 'backlinks-target-reveal' }),
    ]);
    editor.view.dispatch(editor.state.tr.setMeta(targetRevealPluginKey, decorations));
    const element = editor.view.dom.querySelector<HTMLElement>('.backlinks-target-reveal');
    element?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    if (backlinkRevealTimer) clearTimeout(backlinkRevealTimer);
    backlinkRevealTimer = setTimeout(() => {
        if (editor && !editor.isDestroyed) {
            editor.view.dispatch(editor.state.tr.setMeta(targetRevealPluginKey, DecorationSet.empty));
        }
        backlinkRevealTimer = null;
    }, 2000);
    return true;
}
```

Add a scheduler that waits for the source note to load:

```ts
function scheduleBacklinkReveal(path: string, mention: BacklinkMention, request: number, attempts = 0) {
    tick().then(() => requestAnimationFrame(() => {
        if (request !== backlinkRevealRequest || path !== loadedPath || path !== $activeNotePath) {
            if (attempts < 5) {
                setTimeout(() => scheduleBacklinkReveal(path, mention, request, attempts + 1), 50);
            }
            return;
        }
        revealBacklinkText(mention);
    }));
}

async function navigateToBacklink(path: string, title: string, mention?: BacklinkMention) {
    if (!mention) {
        await navigateToWikiLink(path, title);
        return;
    }
    const request = ++backlinkRevealRequest;
    await navigateToWikiLink(path, title);
    scheduleBacklinkReveal(path, mention, request);
}
```

Add the CSS next to the other editor decorations:

```css
:global(.backlinks-target-reveal) {
    background: var(--accent-light);
    outline: 1px solid var(--accent);
    border-radius: 2px;
}
```

- [ ] **Step 4: Add the toggle button**

In the note actions toolbar, immediately after the Outline button (`onclick={toggleOutlinePanel}`), add a button using the same `icon-btn` class:

```svelte
<button
    class="icon-btn"
    class:active={showBacklinks && !showHistory}
    onclick={toggleBacklinksPanel}
    title={$ui('ui.backlinks')}
    aria-label={$ui('ui.backlinks')}
    aria-expanded={showBacklinks && !showHistory}
    aria-controls={backlinksPanelId}
>
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M10 13a5 5 0 0 0 7.07 0l2.83-2.83a5 5 0 0 0-7.07-7.07L11 5" />
        <path d="M14 11a5 5 0 0 0-7.07 0L4.1 13.83a5 5 0 0 0 7.07 7.07L13 19" />
    </svg>
</button>
```

- [ ] **Step 5: Add the panel markup**

After the existing `{#if showOutline && !showHistory}` block and before the `{#if showInfo ...}` block, add:

```svelte
{#if showBacklinks && !showHistory && $activeNote && !isMobile}
    <ResizeHandle
        onResize={handleBacklinksResize}
        label={$ui('ui.resize_backlinks')}
        value={$backlinksWidth}
        min={240}
        max={600}
        controls={backlinksPanelId}
    />
    <BacklinksPanel
        bind:this={backlinksPanel}
        vaultPath={$appConfig?.active_vault ?? ''}
        notePath={$activeNotePath ?? ''}
        width={$backlinksWidth}
        onclose={closeBacklinks}
        onnavigate={navigateToBacklink}
    />
{/if}
```

- [ ] **Step 6: Refresh after path mutations**

In `src/lib/components/AppLayout.svelte`, at the end of `handlePathsMoved`, after the active note has been reloaded, add:

```ts
editor?.refreshBacklinks();
```

- [ ] **Step 7: Run checks and manual verification**

Run: `pnpm check`
Expected: no errors.

Run: `pnpm test`
Expected: existing node tests plus the new `backlinks.test.mjs` pass.

Manual checklist in `pnpm tauri dev`:

1. Open a note that is linked from two other notes. Toggle Backlinks. Verify grouped titles, snippets, highlighted link text, and line numbers.
2. Click a source title: the source note opens and no highlight is applied.
3. Click a mention: the source note opens and the linked text is highlighted for about 2 seconds.
4. Click a mention when the same display text appears twice in the source: the correct occurrence is highlighted.
5. Rename a source note: the panel refreshes and shows the new title/path.
6. Resize the Backlinks panel; restart the app. Verify the width persists and the Outline width is unchanged.
7. Open a note with no backlinks: verify the empty state.
8. Set the editor to source mode and click a mention: verify the note opens and the “not found” notice appears instead of switching modes.
9. On the 4K/Wayland desktop at 200% scale, verify the panel is readable and does not overlap the Outline panel.

- [ ] **Step 8: Commit**

Ask the user for approval, then:

```bash
git add src/lib/components/Editor.svelte src/lib/components/AppLayout.svelte
git commit -m "feat: integrate backlinks panel into editor"
```

---

### Task 6: Nix dev shell and full verification

**Files:**
- Modify: `flake.nix`
- Test: `nix develop`, `nix build .#`

**Interfaces:**
- Produces: `devShells.default` with Node, pnpm, Rust and Tauri Linux build inputs.

- [ ] **Step 1: Add the dev shell**

In `flake.nix`, inside the `flake-utils.lib.eachDefaultSystem` output, add:

```nix
devShells.default = pkgs.mkShell {
  packages = with pkgs; [
    nodejs
    pnpm
    rustc
    cargo
    rustfmt
    clippy
    pkg-config
    webkitgtk_4_1
    libayatana-appindicator
    gtk3
    libsoup_3
    javascriptcoregtk_4_1
    openssl
  ];
};
```

- [ ] **Step 2: Verify the dev shell**

Run: `nix develop -c node --version`
Expected: prints a Node version.

Run: `nix develop -c pnpm --version`
Expected: prints a pnpm version.

Run: `nix develop -c cargo --version`
Expected: prints a cargo version.

- [ ] **Step 3: Run the full verification**

Run: `nix develop -c pnpm install --frozen-lockfile`
Expected: lockfile unchanged; install succeeds.

Run: `nix develop -c pnpm check`
Expected: no errors.

Run: `nix develop -c pnpm test`
Expected: all node tests pass.

Run: `nix develop -c pnpm test:rust`
Expected: all Rust tests pass.

Run: `nix develop -c pnpm lint:rust`
Expected: fmt and clippy pass.

Run: `nix develop -c pnpm build`
Expected: frontend build succeeds.

Run: `nix build .#`
Expected: the package builds and the `helixnotes` binary is produced.

- [ ] **Step 4: Commit**

Ask the user for approval, then:

```bash
git add flake.nix
git commit -m "chore: add development shell"
```

---

## Self-Review

- **Spec coverage:** Backend command/context/exclusions (Task 1), independent width (Task 2), TS/API/helpers (Task 3), panel/i18n (Task 4), editor integration/highlight/refresh (Task 5), Nix dev shell/build (Task 6).
- **Type consistency:** `BacklinkMention` field names match across Rust, TS, tests and panel; `backlinks_width`/`backlinksWidth` match across Rust, store and AppLayout.
- **Review Focus coverage:** duplicate text (Task 1 occurrence + Task 5 manual), code/frontmatter (Task 1), long context (Task 1 clip + Task 4 clamp), rename/move (Task 5 refresh + manual), outside/deleted note (Task 1 error + Task 4 error state).
- **No E2E:** Playwright is intentionally excluded; manual verification covers the UI.
