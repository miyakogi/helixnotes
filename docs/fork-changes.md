# Fork-specific changes

This is a personal fork of [HelixNotes](https://gitlab.com/ArkHost/HelixNotes). It tracks upstream releases and keeps the additions below on top.

The list focuses on user-visible features and behavior changes. See the git history for smaller fixes and implementation details.

## Backlinks and unlinked mentions

- **Backlinks panel**: shows notes that link to the current note, with context snippets, line numbers, expand/collapse controls, and a refresh button. The panel's open state and width are remembered per vault. Clicking a mention opens the source note and highlights the exact occurrence in rich text and Markdown source modes.
- **Unlinked mentions**: a separate section lists other notes that mention the current note's title as plain text without linking to it. Matching is case-insensitive, preserves Japanese and other Unicode titles, and respects ASCII word boundaries. Frontmatter, fenced code, inline code, wiki links, and `[[tag/...]]` references are excluded. Clicking an unlinked mention opens the note and reveals the matching text.

## Inline body tags

- Tags can be written directly in note bodies using any of these forms:
  - `#tag`
  - `#[spaced tags]`
  - `#[[spaced tag]]` (Logseq-style tags)
  - `[[tag/spaced tag]]` (Capacities-style tag references)
- Body tags support Unicode and Japanese text. Bracketed tags preserve internal spaces and casing. Tags inside frontmatter, fenced code, inline code, URLs, HTML, and wiki links are ignored.
- Body tags are combined with frontmatter tags in the sidebar tag list, tag counts, tag filter, note list cards, and note header/info panel. A tag appearing in both places is counted once per note.
- Inline tag completions work in rich text, live preview, and Markdown source modes. They suggest existing tags and also offer a candidate to create the currently typed tag. Selecting a candidate inserts the appropriate syntax (`#tag`, `#[tag]`, or `[[tag/tag]]`).
- Tag completion menus stay closed in code blocks, inline code, and existing wiki-link marks.
- Body tag extraction uses an in-memory cache keyed by note path and file fingerprint. The cache is updated on saves and is not persisted to disk. The sidebar tag list refreshes immediately after body-tag changes are saved.

## Wiki links

- In rich text, `Ctrl+K` / `Cmd+K` opens the link dialog to insert or edit a wiki link, with note suggestions and a fallback for creating a new note.
- Wiki-link completion uses a unified suggestion UI, resolves unresolved links once note titles finish loading, and cleans up stale link marks after link text is deleted.

## Tasks and notifications

- **Date and time due values**: tasks accept `due:YYYY-MM-DD` as well as optional times and offsets such as `due:YYYY-MM-DDTHH:MM`, `due:YYYY-MM-DDTHH:MM:SS`, `due:YYYY-MM-DDTHH:MMZ`, and `due:YYYY-MM-DDTHH:MM+09:00`.
- **Recurring tasks**: tasks support `recur:daily`, `recur:weekly`, `recur:monthly`, and `recur:yearly`, with an optional `until:YYYY-MM-DD` end date. Completing a recurring task creates its next occurrence and preserves the task's other metadata.
- **Task controls**: the Tasks view exposes controls for due date/time, recurrence, and end date, and keeps them in sync when task lines are rewritten.
- **Task due notifications**: optional notifications fire at the due time of tasks that have a time of day. The app must be running.
- **Daily overdue notifications**: optional once-per-day notification at a configurable time (default `09:00`) summarizing overdue tasks. If the app starts after the configured time, it catches up that day. Nothing is sent when there are no overdue tasks. The notification lists up to five tasks and shows how many more are overdue.
- **Task list editing**: typed task markers are converted in rich text lists, rich text task list editing is stabilized, and nested task indentation stays consistent in Markdown source mode.

## Scrolling, layout, and settings

- **Smooth scrolling toggle** for WebKit-based scrolling, configurable in Settings.
- **Discrete wheel scrolling** and improved handling of horizontal and nested scroll containers.
- Notification and scrolling settings are grouped in **Settings → General**.
- Collapsed sidebar keeps navigation icons visible and provides a tags popover.
- Linux navigation history uses `Alt+Left` / `Alt+Right`.
- Calendar sizing adapts to the daily notes panel.

## Fixes and polish

- Recurring task rewrites preserve the editor state and undo history.
- Task parsing and recurrence handling are hardened against malformed or mixed-case tokens.
- Due-task scanning runs only from the main window.
- Wiki links resolve correctly after startup title loading.
- Editor fixes include consistent list/task behavior across Markdown source and rich text modes.
- Font preset updates and various review-driven accessibility and stability fixes.
