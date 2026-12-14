# HelixNotes Backlinks Panel — Design

Personal-use fork of HelixNotes. No upstream pull request.

## Intent

HelixNotes already has tasks, daily notes and an MCP server, but no in-app backlinks. Add a right-side Backlinks panel that shows every note linking to the active note, with the note title and a short context snippet around each link.

## Goals

- Show incoming wiki-link mentions for the active note.
- Group mentions by source note.
- Show the source title and a context snippet around the link.
- Open the source note when a title or snippet is clicked.
- Briefly highlight the linked text after opening the source note.
- Persist an independent panel width per vault.
- Keep the feature desktop-only and local to the fork.

## Non-goals

- No upstream PR.
- No unlinked mentions (plain-text title occurrences without `[[...]]`).
- No graph-view changes.
- No file watcher or live sync.
- No mobile layout.
- No dedicated keyboard shortcut.
- No AppImage build; install through the Nix flake.

## Constraints

- Existing stack: Svelte 5, Tauri 2, Rust, pnpm.
- Do not add new dependencies.
- Reuse the existing graph link-resolution semantics (title, vault-relative path, aliases, headings, table-cell `\|`).
- Panel width: default `300`, clamp `240..=600`, persisted as `backlinks_width` in `VaultState`.
- Context: the link line plus one line before and after, clipped to 400 characters.
- Per-note mention limit: 3 visible, then “show N more”.
- Backend cache: none. Frontend cache: 2 seconds, invalidated on manual refresh and path mutations.
- Highlight duration: 2 seconds.
- i18n: English and Japanese only; other locales fall back to English.

## Approaches considered

### Data

- **A. New `get_backlinks(vault_path, note_path)` command (chosen).** Reuse the note scan and link resolution from the graph code; return only incoming mentions with context. Keeps the graph payload lean.
- B. Extend `get_graph_data` with snippets for every edge. Rejected: large payload and graph-view coupling.
- C. Frontend-only: use graph data and re-read source notes. Rejected: duplicates path/title/alias resolution in TypeScript and causes many extra reads.

### UI

- **A. Right-side sibling panel (chosen).** Matches the existing Outline and Note info panels. No tab infrastructure exists, so a sibling panel is the smallest change.
- B. Tabbed right sidebar. Rejected for v1: larger layout change.
- C. In-content ProseMirror widget. Rejected after the user chose a right sidebar; also more complex.

## Design

### Backend

New command in `src-tauri/src/commands.rs`:

```rust
#[tauri::command]
pub async fn get_backlinks(
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
) -> Result<crate::types::BacklinksData, String>
```

`scan_backlinks(vault_path, note_path)`:

1. Walk markdown notes with the same exclusions as `scan_graph_data` (hidden files, `.helixnotes`, `.sync-conflict-*`, non-markdown).
2. Extract each note's title and wiki-link occurrences.
3. Build title and vault-relative path indexes once.
4. Resolve the target note by canonical path; reject notes outside the vault.
5. For each source note whose links resolve to the target, build mentions.
6. Skip self-links, frontmatter, fenced code blocks, and inline code spans.
7. Collapse duplicate mentions on the same source line.
8. Sort notes by title (case-insensitive), then path.

Data shape (`src-tauri/src/types.rs`):

```rust
pub struct BacklinksData { pub notes: Vec<BacklinkNote> }
pub struct BacklinkNote {
    pub source_path: String,
    pub source_title: String,
    pub mentions: Vec<BacklinkMention>,
}
pub struct BacklinkMention {
    pub line: usize,          // 1-based
    pub before: String,       // previous line + text before the link on its line
    pub link_text: String,    // display text: alias when present, otherwise the link reference
    pub after: String,        // text after the link + next line
    pub occurrence: usize,    // 0-based rank among same-display wiki links in this source note, after frontmatter/code exclusion and before target filtering and per-line dedup; used only as a highlight tie-breaker
}
```

The graph scan is refactored to share the note scan and link resolver. Graph output must not change.

### Frontend

New `src/lib/components/BacklinksPanel.svelte`:

- Props: `vaultPath`, `notePath`, `width`, `onclose`, `onnavigate(path, title, mention?)`.
- Fetches via `getBacklinks` when mounted and when `notePath` changes.
- Exposes `refresh()` for manual refresh and path-mutation refresh.
- 2-second module-level cache keyed by `vaultPath|notePath`.
- Request sequence number prevents stale responses from overwriting newer data.
- Loading, empty, error and retry states.
- Groups by source note; shows title, up to 3 mentions, “show N more”.
- Clicking a title opens the note. Clicking a mention opens the note and requests a highlight.
- Snippet rendering: `before` + highlighted `link_text` + `after`; plain text only, no Markdown rendering.
- Long snippets collapse with “more” after 3 lines; the backend 400-character cap is the hard limit.

`src/lib/utils/backlinks.ts` contains pure helpers:

```ts
sortBacklinkNotes(notes: BacklinkNote[]): BacklinkNote[]
visibleBacklinkMentions(note: BacklinkNote, expanded: boolean, limit = 3): BacklinkMention[]
hiddenBacklinkMentionCount(note: BacklinkNote, limit = 3): number
clampBacklinksWidth(width: number): number
backlinkMentionKey(note: BacklinkNote, mention: BacklinkMention): string
pickBacklinkMatch<T extends { from: number; to: number; beforeText: string; afterText: string }>(
  matches: T[], before: string, after: string
): T | null
```

Types go in `src/lib/types.ts`; the API wrapper goes in `src/lib/api.ts`.

### Editor integration

- Add `showBacklinks` state and a toggle button next to Outline in the note actions.
- Add a `ResizeHandle` and `BacklinksPanel` after the Outline panel in `.editor-body-row`.
- Width store: `backlinksWidth` in `src/lib/stores/app.ts`, persisted through `VaultState.backlinks_width` in `AppLayout.svelte`.
- `refreshBacklinks()` exported from `Editor.svelte`; `AppLayout.handlePathsMoved` calls it after a rename or move.
- Desktop only: do not render the button or panel when `isMobile`.
- Hide the panel while version history is open.
- `navigateToBacklink(path, title, mention?)`:
  - Calls the existing `navigateToWikiLink` so save/flush behavior is inherited.
  - After the note loads, finds rendered matches of `mention.link_text`.
  - Uses `pickBacklinkMatch` with the mention’s `before`/`after` context to choose the correct occurrence; `mention.occurrence` is the tie-breaker.
  - Applies an inline decoration, scrolls it into view, clears after 2 seconds.
  - If no match is found, shows the existing transient notice with a new i18n string; never switches to source mode.

### Persistence

- Rust `VaultState`: `#[serde(default = "default_backlinks_width")] pub backlinks_width: f64`, default `300.0`.
- TS `VaultState`: optional `backlinks_width?: number`.
- `AppLayout` loads and clamps it, saves it, and includes `$backlinksWidth` in the persistence effect.
- The panel is closed on every launch; its open/closed state is not persisted.
- Width is independent from the Outline width.

### i18n keys

English and Japanese:

- `ui.backlinks`
- `ui.close_backlinks`
- `ui.resize_backlinks`
- `ui.no_backlinks`
- `ui.backlinks_loading`
- `ui.backlinks_failed`
- `ui.backlinks_more` (`{value0}` count)
- `ui.backlinks_show_less`
- `ui.backlinks_line` (`{value0}` line number)
- `ui.backlink_not_found`
- `ui.backlinks_open_source`

## Builder calls

- Exact command name and struct field names above.
- Sequence-token implementation and 2-second cache.
- Loading, empty, error and retry presentation.
- Accessibility labels and keyboard behavior inside the panel.
- Rust unit tests and frontend node tests; no Playwright.
- Flake devShell package list.

## Acceptance criteria

- Opening the Backlinks panel lists all incoming wiki-link mentions for the active note.
- Alias, heading, vault-relative path and table-cell links resolve the same way as the graph.
- Frontmatter, fenced/inline code and self-links do not appear.
- Each title and snippet opens the source note.
- The linked text is highlighted for 2 seconds after opening, when found in the rendered note.
- Panel width survives a restart and is independent from the Outline width.
- `pnpm check`, `pnpm test`, `pnpm test:rust`, `pnpm lint:rust`, `pnpm build` and `nix build .#` pass.
