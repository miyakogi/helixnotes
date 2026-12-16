use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

fn is_tag_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/')
}

fn normalize_bracket(inner: &str) -> String {
    inner.trim().to_string()
}

fn is_escaped_at(line: &str, index: usize) -> bool {
    let bytes = line.as_bytes();
    let mut slashes = 0;
    let mut i = index;
    while i > 0 && bytes[i - 1] == b'\\' {
        slashes += 1;
        i -= 1;
    }
    slashes % 2 == 1
}

fn starts_url(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    let starts_with_ignore_case = |prefix: &[u8]| {
        bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix)
    };
    if starts_with_ignore_case(b"mailto:") || starts_with_ignore_case(b"www.") {
        return true;
    }
    let mut i = 0;
    if bytes.first().is_none_or(|b| !b.is_ascii_alphabetic()) {
        return false;
    }
    i += 1;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'+' | b'.' | b'-'))
    {
        i += 1;
    }
    i + 2 < bytes.len() && &bytes[i..i + 3] == b"://"
}

/// Line prefix for a fenced code block: up to any indentation, then 3+ backticks/tildes.
fn fence_marker(line: &str) -> Option<(char, usize, &str)> {
    let rest = line.trim_start_matches([' ', '\t']);
    let marker = rest.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let count = rest.chars().take_while(|&ch| ch == marker).count();
    if count < 3 {
        return None;
    }
    Some((marker, count, &rest[count..]))
}

fn push_unique(tags: &mut Vec<String>, seen: &mut HashSet<String>, tag: String) {
    if seen.insert(tag.clone()) {
        tags.push(tag);
    }
}

pub fn extract_inline_tags(body: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut seen = HashSet::new();
    let mut fence: Option<(char, usize)> = None;
    let mut in_html_comment = false;

    for raw_line in body.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let mut scan_from = 0;

        if in_html_comment {
            if let Some(close) = line.find("-->") {
                in_html_comment = false;
                scan_from = close + 3;
            } else {
                continue;
            }
        }

        if let Some((marker, count, info)) = fence_marker(line) {
            if let Some((open_char, open_len)) = fence {
                if marker == open_char && count >= open_len && info.trim().is_empty() {
                    fence = None;
                }
                continue;
            }
            if !(marker == '`' && info.contains('`')) {
                fence = Some((marker, count));
                continue;
            }
        }
        if fence.is_some() {
            continue;
        }

        let bytes = line.as_bytes();
        let mut i = scan_from;
        while i < line.len() {
            let ch = line[i..].chars().next().unwrap();

            if in_html_comment {
                if let Some(close) = line[i..].find("-->") {
                    in_html_comment = false;
                    i += close + 3;
                    continue;
                }
                break;
            }

            if ch == '\\' {
                if let Some(next) = line[i + 1..].chars().next() {
                    if next.is_ascii_punctuation() {
                        i += 1 + next.len_utf8();
                        continue;
                    }
                }
                i += 1;
                continue;
            }

            if ch == '`' {
                let open = i;
                let mut run = 0;
                while i + run < bytes.len() && bytes[i + run] == b'`' {
                    run += 1;
                }
                let mut j = i + run;
                let mut closed = false;
                while j < bytes.len() {
                    if bytes[j] == b'`' {
                        let mut close_run = 0;
                        while j + close_run < bytes.len() && bytes[j + close_run] == b'`' {
                            close_run += 1;
                        }
                        if close_run == run {
                            i = j + close_run;
                            closed = true;
                            break;
                        }
                        j += close_run;
                    } else {
                        j += 1;
                    }
                }
                if !closed {
                    i = open + run;
                }
                continue;
            }

            if ch == '<' {
                if line[i..].starts_with("<!--") {
                    if let Some(close) = line[i + 4..].find("-->") {
                        i += 4 + close + 3;
                        continue;
                    }
                    in_html_comment = true;
                    break;
                }
                if let Some(next) = line[i + 1..].chars().next() {
                    if next.is_ascii_alphabetic() || next == '/' || next == '!' {
                        if let Some(close) = line[i + 1..].find('>') {
                            i += 1 + close + 1;
                            continue;
                        }
                    }
                }
            }

            if starts_url(&line[i..]) {
                let prev_ascii_alnum = line[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|prev| prev.is_ascii_alphanumeric());
                if !prev_ascii_alnum {
                    let mut j = i;
                    while j < line.len() {
                        let url_ch = line[j..].chars().next().unwrap();
                        if url_ch.is_whitespace()
                            || matches!(url_ch, '<' | '>' | '"' | '\'' | '`' | ')' | ']' | '}')
                        {
                            break;
                        }
                        j += url_ch.len_utf8();
                    }
                    i = j;
                    continue;
                }
            }

            if ch == '[' && line[i + 1..].starts_with('[') {
                if let Some(close) = line[i + 2..].find("]]") {
                    let inner = &line[i + 2..i + 2 + close];
                    if !line[..i].ends_with('!') {
                        if let Some(rest) = inner.strip_prefix("tag/") {
                            let tag = normalize_bracket(rest);
                            if !tag.is_empty() {
                                push_unique(&mut tags, &mut seen, tag);
                            }
                        }
                    }
                    i += 2 + close + 2;
                    continue;
                }
                i += 1;
                continue;
            }

            if ch == '#' {
                if line[i + 1..].starts_with("[[") {
                    // Legacy spaced-tag notation (#[[Linux Kernel]]) overlaps the newer #[text] form.
                    if let Some(close) = line[i + 3..].find("]]") {
                        let tag = normalize_bracket(&line[i + 3..i + 3 + close]);
                        if !tag.is_empty() {
                            push_unique(&mut tags, &mut seen, tag);
                        }
                        i += 3 + close + 2;
                        continue;
                    }
                    i += 1;
                    continue;
                }
                if line[i + 1..].starts_with('[') {
                    if let Some(close) = line[i + 2..].find(']') {
                        let tag = normalize_bracket(&line[i + 2..i + 2 + close]);
                        if !tag.is_empty() {
                            push_unique(&mut tags, &mut seen, tag);
                        }
                        i += 2 + close + 1;
                        continue;
                    }
                    i += 2;
                    continue;
                }

                let prev = line[..i].chars().next_back();
                let boundary_ok =
                    prev.is_none_or(|p| !is_tag_char(p) && p != '#') && !is_escaped_at(line, i);
                if boundary_ok {
                    let mut j = i + 1;
                    while j < line.len() {
                        let next = line[j..].chars().next().unwrap();
                        if !is_tag_char(next) {
                            break;
                        }
                        j += next.len_utf8();
                    }
                    let raw_name = &line[i + 1..j];
                    if !raw_name.is_empty() && raw_name.chars().any(|c| c.is_alphabetic()) {
                        push_unique(&mut tags, &mut seen, raw_name.to_string());
                        i = j;
                        continue;
                    }
                }
            }

            i += ch.len_utf8();
        }
    }

    tags
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileFingerprint {
    len: u64,
    modified: Option<SystemTime>,
}

fn file_fingerprint(path: &Path) -> Option<FileFingerprint> {
    let metadata = fs::metadata(path).ok()?;
    Some(FileFingerprint {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

struct CachedInlineTags {
    fingerprint: FileFingerprint,
    tags: Vec<String>,
}

/// Cache of body-derived inline tags keyed by path and file fingerprint.
/// Avoids reading full note bodies during repeated list/tag scans.
#[derive(Default)]
pub struct InlineTagCache {
    entries: Mutex<HashMap<PathBuf, CachedInlineTags>>,
}

impl InlineTagCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, path: &Path) -> Option<Vec<String>> {
        let fingerprint = file_fingerprint(path)?;
        let entries = self.entries.lock();
        entries
            .get(path)
            .filter(|entry| entry.fingerprint == fingerprint)
            .map(|entry| entry.tags.clone())
    }

    pub fn insert(&self, path: &Path, tags: Vec<String>) {
        let Some(fingerprint) = file_fingerprint(path) else {
            return;
        };
        self.entries
            .lock()
            .insert(path.to_path_buf(), CachedInlineTags { fingerprint, tags });
    }

    pub fn retain_vault(&self, vault_path: &Path, keep: &HashSet<PathBuf>) {
        self.entries
            .lock()
            .retain(|path, _| !path.starts_with(vault_path) || keep.contains(path));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::super::inline_tags::extract_inline_tags;

    fn tags(text: &str) -> Vec<String> {
        extract_inline_tags(text)
    }

    #[test]
    fn extracts_simple_latin_and_japanese_tags() {
        assert_eq!(
            tags("#work and #日本語タグ、#仕事-2026 #parent/child　#全角スペース区切り"),
            vec![
                "work",
                "日本語タグ",
                "仕事-2026",
                "parent/child",
                "全角スペース区切り"
            ]
        );
    }

    #[test]
    fn simple_tag_boundaries_follow_tag_characters_punctuation_and_japanese_adjacency() {
        assert_eq!(
            tags("(#one) #two. #three、#four:"),
            vec!["one", "two", "three", "four"]
        );
        assert_eq!(tags("「#日本語」と、#タグ"), vec!["日本語", "タグ"]);
        assert!(tags("日本語#glued foo#glued a_#glued C#tag").is_empty());
        assert!(tags("日本語 # spaced").is_empty());
        assert_eq!(tags("#日本語タグです"), vec!["日本語タグです"]);
    }

    #[test]
    fn bracketed_tags_allow_spaces_and_preserve_internal_whitespace() {
        assert_eq!(
            tags("これは#[日本語 タグ]です。 #[  spaced\t tags  ] #[] #[   ]"),
            vec!["日本語 タグ", "spaced\t tags"]
        );
        assert_eq!(
            tags("#[two  spaces] #[full　width]"),
            vec!["two  spaces", "full　width"]
        );
        assert!(tags("#[unterminated tag").is_empty());
        assert!(tags("#[first line\nsecond]").is_empty());
        assert_eq!(tags("#[2026] #[_]"), vec!["2026", "_"]);
    }

    #[test]
    fn legacy_double_bracket_tags_parse_as_their_inner_tag_without_stray_brackets() {
        assert_eq!(
            tags("#[[Linux Kernel]] and #[[CPU Scheduler]] #[[dotfiles]]"),
            vec!["Linux Kernel", "CPU Scheduler", "dotfiles"]
        );
        assert!(tags("#[[unclosed [Linux]").is_empty());
    }

    #[test]
    fn capacities_style_tag_links_parse_as_inline_tags_and_plain_wiki_links_stay_ignored() {
        assert_eq!(
            tags("[[tag/Linux Kernel]] and [[tag/CPU Scheduler]] with [[Wiki Link]]"),
            vec!["Linux Kernel", "CPU Scheduler"]
        );
        assert!(tags("[[tag/unclosed").is_empty());
        assert!(tags("![[tag/embed]]").is_empty());
        assert_eq!(tags("`[[tag/code]]` [[tag/real]]"), vec!["real"]);
    }

    #[test]
    fn tag_names_preserve_case_and_deduplicate_in_order() {
        assert_eq!(tags("#Work #a #WORK #a"), vec!["Work", "a", "WORK"]);
        assert_eq!(
            tags("#[Mixed   Case] #[mixed case]"),
            vec!["Mixed   Case", "mixed case"]
        );
        assert_eq!(tags("#123 #2026goals"), vec!["2026goals"]);
    }

    #[test]
    fn headings_code_urls_wiki_links_html_and_escapes_are_ignored() {
        let text = [
            "# Heading",
            "## Title #heading-tag",
            "```md",
            "# fenced-tag",
            "```",
            "~~~",
            "# tilde-tag",
            "~~~",
            "`#inline-tag` and ``#double-code`` after #real",
            "https://example.com/?q=#url-tag www.example.com/#www-tag <https://x.test/?q=#auto-tag>",
            "[[Note#heading]] [[#wiki-tag]]",
            "<span style=\"color:#style-tag\">x</span> <!-- #comment-tag -->",
            "\\#escaped-tag and \\\\#after-backslash",
        ]
        .join("\n");
        assert_eq!(tags(&text), vec!["heading-tag", "real", "after-backslash"]);
    }

    #[test]
    fn multiline_html_comments_hide_tags_until_they_close() {
        assert_eq!(tags("<!-- hidden\n#inside\n-->\n#shown"), vec!["shown"]);
    }

    #[test]
    fn inline_tags_in_mixed_japanese_prose_keep_wikilinks_apart_and_spaces_whole() {
        assert_eq!(
            tags("- [[HelixNotes]]を更新 #helixnotes #[helix notes]"),
            vec!["helixnotes", "helix notes"]
        );
        assert_eq!(
            tags("既存の #[my  spaced tag] を残す"),
            vec!["my  spaced tag"]
        );
    }

    #[test]
    fn tag_cache_reuses_entries_until_file_fingerprint_changes_and_prunes_by_vault() {
        use super::super::inline_tags::InlineTagCache;
        use std::collections::HashSet;
        use std::fs;
        use std::path::PathBuf;

        let vault = tempfile::tempdir().unwrap();
        let note = vault.path().join("Note.md");
        fs::write(&note, "#one").unwrap();
        let cache = InlineTagCache::new();
        assert_eq!(cache.get(&note), None);
        cache.insert(&note, vec!["one".to_string()]);
        assert_eq!(cache.get(&note), Some(vec!["one".to_string()]));
        cache.insert(&note, vec!["stale".to_string()]);
        fs::write(&note, "#two and a longer body").unwrap();
        assert_eq!(cache.get(&note), None);
        cache.insert(&note, vec!["two".to_string()]);
        assert_eq!(cache.get(&note), Some(vec!["two".to_string()]));

        let removed = vault.path().join("Removed.md");
        fs::write(&removed, "#removed").unwrap();
        cache.insert(&removed, vec!["removed".to_string()]);
        let outside = tempfile::tempdir().unwrap();
        let external = outside.path().join("External.md");
        fs::write(&external, "#external").unwrap();
        cache.insert(&external, vec!["external".to_string()]);

        let keep: HashSet<PathBuf> = [note.clone()].into_iter().collect();
        cache.retain_vault(vault.path(), &keep);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&note), Some(vec!["two".to_string()]));
        assert_eq!(cache.get(&external), Some(vec!["external".to_string()]));
        assert_eq!(cache.get(&removed), None);
    }
}
