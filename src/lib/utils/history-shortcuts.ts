/**
 * Whether Alt+Left/Right history shortcuts must yield to the focused element.
 *
 * On macOS, Option+Arrow moves by word in text fields and the rich editor, so
 * history yields there. CodeMirror binds Alt+Arrow on every platform for syntax
 * movement, so the source editor always keeps the keys. On Linux and Windows
 * word movement uses Ctrl+Arrow, leaving Alt+Arrow free for history navigation.
 */
export function editableTargetKeepsHistoryKeys(target: unknown, platformIsMac: boolean): boolean {
	if (!target || typeof target !== 'object') return false;
	const element = target as { isContentEditable?: boolean; closest?: (selector: string) => unknown };
	if (typeof element.closest !== 'function') return false;
	if (element.closest('.cm-editor')) return true;
	if (!platformIsMac) return false;
	return !!element.isContentEditable || !!element.closest('input, textarea');
}
