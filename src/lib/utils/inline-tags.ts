export interface InlineTagMatch {
  from: number;
  to: number;
  tag: string;
  bracketed: boolean;
}

export interface InlineTagPrefix {
  from: number;
  query: string;
  bracketed: boolean;
  capacities?: boolean;
}

const TAG_CHAR_RE = /^[\p{L}\p{N}_/-]$/u;
const LETTER_RE = /\p{L}/u;
const HTML_TAG_START_RE = /[A-Za-z/!]/;
const URL_START_RE = /^(?:[A-Za-z][A-Za-z0-9+.-]*:\/\/|mailto:|www\.)/i;
const URL_STOP_RE = /[\s<>"'`)\]} ]/;

function isTagChar(ch: string): boolean {
  return ch.length > 0 && TAG_CHAR_RE.test(ch);
}

function isAsciiPunctuation(ch: string): boolean {
  if (ch.length !== 1) return false;
  const code = ch.charCodeAt(0);
  return (code >= 0x21 && code <= 0x2f) || (code >= 0x3a && code <= 0x40)
    || (code >= 0x5b && code <= 0x60) || (code >= 0x7b && code <= 0x7e);
}

function charAtCodePoint(text: string, index: number): string {
  const cp = text.codePointAt(index);
  return cp === undefined ? '' : String.fromCodePoint(cp);
}

function isEscapedAt(text: string, index: number): boolean {
  let slashes = 0;
  for (let i = index - 1; i >= 0 && text[i] === '\\'; i--) slashes++;
  return slashes % 2 === 1;
}

/** Trim outer whitespace while preserving the authored tag (case and internal spaces). */
export function normalizeInlineTagName(name: string): string {
  return name.trim();
}

export function isSimpleInlineTagName(name: string): boolean {
  if (!name || !LETTER_RE.test(name)) return false;
  for (const ch of name) {
    if (!isTagChar(ch)) return false;
  }
  return true;
}

/** Markdown representation for a tag name, or null when it cannot be represented safely. */
export function formatInlineTag(name: string): string | null {
  if (!name || /[\r\n\]]/.test(name)) return null;
  return isSimpleInlineTagName(name) ? `#${name}` : `#[${name}]`;
}

/** Capacities-style spaced tag reference written as `[[tag/name]]`. */
export function formatCapacitiesTag(name: string): string | null {
  if (!name || /[\r\n\]]/.test(name)) return null;
  return `[[tag/${name}]]`;
}

/** Markdown insertion for a brand-new tag typed in the current completion mode. */
export function formatCreatedInlineTag(name: string, bracketed: boolean, capacities: boolean): string | null {
  if (!name || /[\r\n\]]/.test(name)) return null;
  if (capacities) return formatCapacitiesTag(name);
  if (bracketed) return `#[${name}]`;
  return formatInlineTag(name);
}

/** The typed query as a new-tag candidate, unless an existing tag already has that exact name. */
export function newInlineTagCandidate(
  tags: readonly (readonly [string, number])[],
  query: string,
  bracketed: boolean,
  capacities: boolean
): string | null {
  const name = normalizeInlineTagName(query);
  if (!name) return null;
  if (tags.some(([rawName]) => normalizeInlineTagName(rawName) === name)) return null;
  return formatCreatedInlineTag(name, bracketed, capacities) ? name : null;
}

export function findInlineTags(text: string): InlineTagMatch[] {
  const matches: InlineTagMatch[] = [];
  let fence: { char: string; length: number } | null = null;
  let inHtmlComment = false;
  let lineOffset = 0;

  const lines = text.split('\n');
  for (const rawLine of lines) {
    const line = rawLine.endsWith('\r') ? rawLine.slice(0, -1) : rawLine;
    const addLineOffset = rawLine.length + 1;

    let scanFrom = 0;
    if (inHtmlComment) {
      const close = line.indexOf('-->');
      if (close < 0) { lineOffset += addLineOffset; continue; }
      inHtmlComment = false;
      scanFrom = close + 3;
    }

    const fenceMatch = /^[ \t]*(`{3,}|~{3,})(.*)$/.exec(line);
    if (fence) {
      if (fenceMatch && fenceMatch[1][0] === fence.char
        && fenceMatch[1].length >= fence.length && fenceMatch[2].trim() === '') {
        fence = null;
      }
      lineOffset += addLineOffset;
      continue;
    }
    if (fenceMatch && !(fenceMatch[1][0] === '`' && fenceMatch[2].includes('`'))) {
      fence = { char: fenceMatch[1][0], length: fenceMatch[1].length };
      lineOffset += addLineOffset;
      continue;
    }

    let i = scanFrom;
    while (i < line.length) {
      const ch = charAtCodePoint(line, i);

      if (inHtmlComment) {
        const close = line.indexOf('-->', i);
        if (close < 0) { i = line.length; break; }
        inHtmlComment = false;
        i = close + 3;
        continue;
      }

      if (ch === '\\') {
        const next = charAtCodePoint(line, i + 1);
        if (next && isAsciiPunctuation(next)) { i += 1 + next.length; continue; }
        i += 1;
        continue;
      }

      if (ch === '`') {
        let run = 0;
        while (line[i + run] === '`') run++;
        let j = i + run;
        let closed = false;
        while (j < line.length) {
          if (line[j] !== '`') { j++; continue; }
          let closeRun = 0;
          while (line[j + closeRun] === '`') closeRun++;
          if (closeRun === run) { i = j + closeRun; closed = true; break; }
          j += closeRun;
        }
        if (!closed) i += run;
        continue;
      }

      if (ch === '<') {
        if (line.startsWith('<!--', i)) {
          const close = line.indexOf('-->', i + 4);
          if (close < 0) { inHtmlComment = true; i = line.length; break; }
          i = close + 3;
          continue;
        }
        const next = charAtCodePoint(line, i + 1);
        if (next && HTML_TAG_START_RE.test(next)) {
          const close = line.indexOf('>', i + 1);
          if (close >= 0) { i = close + 1; continue; }
        }
      }

      if (URL_START_RE.test(line.slice(i)) && (i === 0 || !/[A-Za-z0-9]/.test(line[i - 1]))) {
        let j = i + 1;
        while (j < line.length && !URL_STOP_RE.test(line[j])) j++;
        i = j;
        continue;
      }

      if (ch === '[' && line[i + 1] === '[' && line[i - 1] !== '!') {
        const close = line.indexOf(']]', i + 2);
        if (close >= 0) {
          const inner = line.slice(i + 2, close);
          if (inner.startsWith('tag/')) {
            const tag = normalizeInlineTagName(inner.slice(4));
            if (tag) matches.push({ from: lineOffset + i, to: lineOffset + close + 2, tag, bracketed: true });
          }
          i = close + 2;
          continue;
        }
        i += 1;
        continue;
      }

      if (ch === '#') {
        if (line[i + 1] === '[' && line[i + 2] === '[') {
          // Legacy spaced-tag notation (#[[Linux Kernel]]) overlaps the newer #[text] form.
          const close = line.indexOf(']]', i + 3);
          if (close >= 0) {
            const tag = normalizeInlineTagName(line.slice(i + 3, close));
            if (tag) matches.push({ from: lineOffset + i, to: lineOffset + close + 2, tag, bracketed: true });
            i = close + 2;
            continue;
          }
          i += 1;
          continue;
        }
        if (line[i + 1] === '[') {
          const close = line.indexOf(']', i + 2);
          if (close >= 0) {
            const tag = normalizeInlineTagName(line.slice(i + 2, close));
            if (tag) matches.push({ from: lineOffset + i, to: lineOffset + close + 1, tag, bracketed: true });
            i = close + 1;
            continue;
          }
          i += 2;
          continue;
        }

        const prev = i > 0 ? charAtCodePoint(line, i - 1) : '';
        const boundaryOk = (!prev || (!isTagChar(prev) && prev !== '#')) && !isEscapedAt(line, i);
        if (boundaryOk) {
          let j = i + 1;
          while (j < line.length) {
            const next = charAtCodePoint(line, j);
            if (!isTagChar(next)) break;
            j += next.length;
          }
          const rawName = line.slice(i + 1, j);
          if (rawName && LETTER_RE.test(rawName)) {
            matches.push({ from: lineOffset + i, to: lineOffset + j, tag: rawName, bracketed: false });
            i = j;
            continue;
          }
        }
      }

      i += ch.length || 1;
    }
    lineOffset += addLineOffset;
  }
  return matches;
}

export function extractInlineTags(text: string): string[] {
  const seen = new Set<string>();
  const result: string[] = [];
  for (const match of findInlineTags(text)) {
    if (seen.has(match.tag)) continue;
    seen.add(match.tag);
    result.push(match.tag);
  }
  return result;
}

/** The inline tag query being typed at the end of a text fragment, if any. */
export function inlineTagPrefixAt(textBefore: string): InlineTagPrefix | null {
  const capacities = /\[\[tag\/([^\]\r\n]*)$/.exec(textBefore);
  if (capacities) {
    const from = capacities.index;
    const beforeOpen = from > 0 ? textBefore[from - 1] : '';
    if (beforeOpen !== '#' && beforeOpen !== '!' && !isEscapedAt(textBefore, from)) {
      return { from, query: capacities[1], bracketed: true, capacities: true };
    }
  }
  const bracket = /#\[([^\]\r\n]*)$/.exec(textBefore);
  if (bracket) {
    const from = bracket.index;
    if (!isEscapedAt(textBefore, from)) {
      return { from, query: bracket[1], bracketed: true };
    }
  }
  const simple = /#([\p{L}\p{N}_/-]*)$/u.exec(textBefore);
  if (!simple) return null;
  const from = simple.index;
  const prev = from > 0 ? charAtCodePoint(textBefore, from - 1) : '';
  if (prev && (isTagChar(prev) || prev === '#')) return null;
  if (isEscapedAt(textBefore, from)) return null;
  return { from, query: simple[1], bracketed: false };
}
