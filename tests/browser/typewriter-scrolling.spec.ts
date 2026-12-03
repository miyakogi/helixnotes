import { expect, test, type Page } from '@playwright/test';

test.use({ viewport: { width: 390, height: 800 }, isMobile: true, hasTouch: true });

test.beforeEach(async ({ page }) => {
	await page.addInitScript(() => {
		const android = new URLSearchParams(location.search).has('resize');
		Object.assign(window, { __HELIX_PLATFORM__: { mobile: true, android, ios: !android } });
		// Simulate an iOS keyboard: the visual viewport shrinks while layout retains its height.
		if (!android) Object.defineProperty(window.visualViewport!, 'height', { get: () => 360 });
	});
});

async function openEditor(page: Page, mode: string, { enabled = true, resize = false } = {}) {
	await page.goto(`/?fixture=typewriter&mode=${mode}${enabled ? '&enabled' : ''}${resize ? '&resize' : ''}`);
	const editor = page.locator(mode === 'rich' ? '.tiptap[contenteditable=true]' : '.cm-content[contenteditable=true]');
	await expect(editor).toBeVisible();
	await expect(editor).toContainText('Paragraph 1');
	// Simulate Android adjustResize, which shrinks the layout instead.
	if (resize) await page.setViewportSize({ width: 390, height: 360 });
	await editor.press('Control+End');
	await page.keyboard.insertText('x');
	await expect(editor).toContainText('Paragraph 48x');
	return editor;
}

async function centerDistance(page: Page): Promise<number> {
	return page.evaluate(() => {
		const editor = document.activeElement;
		const surface = editor?.closest('.cm-scroller') ?? editor?.closest('.editor-body');
		const selection = window.getSelection();
		if (!surface || !selection?.rangeCount) return Infinity;
		const caret = selection.getRangeAt(0).getBoundingClientRect();
		if (!caret.height) return Infinity;
		const bounds = surface.getBoundingClientRect();
		const toolbar = document.querySelector('.editor-formatting-bar')?.getBoundingClientRect();
		const viewport = window.visualViewport!;
		const top = Math.max(bounds.top, viewport.offsetTop);
		const bottom = Math.min(bounds.bottom, viewport.offsetTop + viewport.height, toolbar?.top ?? Infinity);
		return Math.abs((caret.top + caret.bottom - top - bottom) / 2);
	});
}

for (const mode of ['rich', 'live', 'source']) {
	test(`centers the last line above the mobile keyboard in ${mode}`, async ({ page }) => {
		await openEditor(page, mode);
		await expect.poll(() => centerDistance(page)).toBeLessThan(6);
		await page.keyboard.press('Enter');
		await page.keyboard.insertText('New line' + ' wraps'.repeat(30));
		await expect.poll(() => centerDistance(page)).toBeLessThan(6);
	});
}

test('centers the last line when the keyboard shrinks the layout viewport', async ({ page }) => {
	await openEditor(page, 'rich', { resize: true });
	await expect.poll(() => centerDistance(page)).toBeLessThan(6);
});

test('manual scroll lasts until the next edit', async ({ page }) => {
	const editor = await openEditor(page, 'rich');
	await expect.poll(() => centerDistance(page)).toBeLessThan(6);
	const surface = editor.locator('xpath=ancestor::div[contains(@class, "editor-body")][1]');
	await surface.evaluate(async element => {
		element.scrollTop -= 120;
		await new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
	});
	await expect.poll(() => centerDistance(page)).toBeGreaterThan(100);
	await page.keyboard.insertText('y');
	await expect.poll(() => centerDistance(page)).toBeLessThan(6);
});

test('a config without the preference keeps native scrolling', async ({ page }) => {
	await openEditor(page, 'rich', { enabled: false });
	await expect.poll(() => centerDistance(page)).toBeGreaterThan(80);
});

test('mobile Editor settings can enable and disable the saved preference', async ({ page }) => {
	await page.goto('/?fixture=typewriter&settings');
	const toggle = page.getByRole('switch', { name: 'Typewriter scrolling' });
	await expect(toggle).not.toBeChecked();
	await toggle.click();
	await expect(toggle).toBeChecked();
	await page.reload();
	await expect(toggle).toBeChecked();
	await toggle.click();
	await expect(toggle).not.toBeChecked();
	await page.reload();
	await expect(toggle).not.toBeChecked();
});
