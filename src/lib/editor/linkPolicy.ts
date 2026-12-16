/**
 * URLs that the rich editor auto-links while typing prose. Shared with the
 * link modal so both places agree on what counts as an external URL.
 */
export function isAutoLinkUrl(url: string): boolean {
	return /^https?:\/\//.test(url);
}

/**
 * Inputs that are clearly external links in the link modal: auto-linked URLs
 * and other explicit schemes (mailto:, tel:, ...). Plain text, domains without
 * a scheme and note names stay note references.
 */
export function isExternalLinkInput(url: string): boolean {
	return isAutoLinkUrl(url) || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(url);
}
