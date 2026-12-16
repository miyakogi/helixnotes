export type TaskTextPart = { text: string; link: boolean };

/**
 * Split task text into plain runs and wiki-links, each link shown by its label:
 * the alias of `[[Note|alias]]`, otherwise the reference itself.
 */
export function taskTextParts(text: string): TaskTextPart[] {
	const parts: TaskTextPart[] = [];
	let plain = '';
	let pos = 0;
	while (pos < text.length) {
		const start = text.indexOf('[[', pos);
		const end = start < 0 ? -1 : text.indexOf(']]', start + 2);
		if (end < 0) break;
		const raw = text.slice(start + 2, end);
		if (raw.startsWith('tag/')) {
			plain += text.slice(pos, end + 2);
			pos = end + 2;
			continue;
		}
		const pipe = raw.indexOf('|');
		const label = (pipe < 0 ? raw : raw.slice(pipe + 1)).trim() || raw.slice(0, Math.max(pipe, 0)).trim();
		if (!label || raw.includes(']') || raw.includes('[')) {
			// Not a wiki-link: keep the brackets and look again just past them.
			plain += text.slice(pos, start + 2);
			pos = start + 2;
			continue;
		}
		plain += text.slice(pos, start);
		if (plain) parts.push({ text: plain, link: false });
		plain = '';
		parts.push({ text: label, link: true });
		pos = end + 2;
	}
	plain += text.slice(pos);
	if (plain) parts.push({ text: plain, link: false });
	return parts;
}
