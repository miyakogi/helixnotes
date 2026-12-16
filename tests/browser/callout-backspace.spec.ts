import { expect, test, type Page } from '@playwright/test';

// Issue #278: a callout or collapsible section must be removable with Backspace, also on the
// first line of a note.

test.beforeEach(async ({ page }) => {
	await page.goto('/?fixture=roundtrip');
	await page.waitForFunction(() => (window as any).roundTripFixture?.ready());
});

const load = (page: Page, markdown: string): Promise<string> =>
	page.evaluate((content) => (window as any).roundTripFixture.rich(content), markdown);
const body = (page: Page): Promise<string> => page.evaluate(() => (window as any).roundTripFixture.body());

/** Puts the caret at the start of the n-th text block of the note, counted from 0. */
const caretAtBlock = (page: Page, index: number) => page.evaluate((wanted) => {
	const editor = (document.querySelector('.tiptap') as any).editor;
	let seen = 0;
	let position = -1;
	editor.state.doc.descendants((node: any, pos: number) => {
		if (node.isTextblock && seen++ === wanted) position = pos + 1;
	});
	editor.view.focus();
	editor.commands.setTextSelection(position);
}, index);

test('Backspace at the start of a callout on the first line removes it and keeps its text', async ({ page }) => {
	for (const [note, expected] of [
		['> [!note]\n> \n', '\n'],
		['> [!warning] Title\n> body\n', 'body\n'],
		['> [!note] Title\n> one\n>\n> two\n\nafter\n', 'one\n\ntwo\n\nafter\n'],
		['> [!note]\n> # Head\n>\n> text\n>\n> - item\n', '# Head\n\ntext\n\n- item\n'],
	]) {
		await load(page, note);
		await caretAtBlock(page, 0);
		await page.keyboard.press('Backspace');
		expect(await body(page)).toBe(expected);
		// The caret stays where it was, at the start of the text that was in the callout.
		await page.keyboard.insertText('X');
		expect(await body(page)).toBe(expected === '\n' ? 'X\n' : expected.replace(/^(# )?/, '$1X'));
	}
});

test('Backspace at the start of a callout below other text unwraps it, then joins as usual', async ({ page }) => {
	await load(page, 'before\n\n> [!note] T\n> one\n>\n> two\n');
	await caretAtBlock(page, 1);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('before\n\none\n\ntwo\n');
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('beforeone\n\ntwo\n');
});

test('Backspace inside a callout, away from its start, edits text as before', async ({ page }) => {
	await load(page, '> [!note] T\n> one\n>\n> two\n');
	await caretAtBlock(page, 1);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('> [!note] T\n> onetwo\n');
	// An inner callout is removed on its own.
	await load(page, '> [!note]\n> > [!tip]\n> > inner\n');
	await caretAtBlock(page, 0);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('> [!note]\n> inner\n');
});

test('Backspace below a folded callout selects it instead of moving text into the hidden body', async ({ page }) => {
	const note = '> [!note]- Folded\n> hidden\n\nafter\n';
	await load(page, note);
	await caretAtBlock(page, 1);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe(note);
	await expect(page.locator('.callout.ProseMirror-selectednode')).toHaveCount(1);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('after\n');
	// An open callout still takes the line in, like a quote does.
	await load(page, '> [!note]\n> shown\n\nafter\n');
	await caretAtBlock(page, 1);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('> [!note]\n> shown\n>\n> after\n');
});

test('Backspace in an empty callout title removes the callout, also when it is folded', async ({ page }) => {
	await load(page, '> [!note]- T\n> one\n>\n> two\n\nafter\n');
	const title = page.locator('.callout-title');
	await title.click();
	await page.keyboard.press('End');
	await page.keyboard.press('Backspace');
	await expect(title).toHaveValue('');
	expect(await body(page)).toContain('> one');
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('one\n\ntwo\n\nafter\n');
	await page.keyboard.insertText('X');
	expect(await body(page)).toBe('Xone\n\ntwo\n\nafter\n');
});

/** Selects the top-level block at `index` as a node. */
const selectBlock = (page: Page, index: number) => page.evaluate((wanted) => {
	const editor = (document.querySelector('.tiptap') as any).editor;
	let position = 0;
	for (let i = 0; i < wanted; i++) position += editor.state.doc.child(i).nodeSize;
	editor.view.focus();
	editor.commands.setNodeSelection(position);
}, index);

const section = '<details><summary>Sum</summary><p>body</p></details>';

test('a selected callout or collapsible section is removed by Backspace and by Delete', async ({ page }) => {
	for (const key of ['Backspace', 'Delete']) {
		for (const block of ['> [!note] T\n> one\n>\n> two\n', `${section}\n`]) {
			await load(page, `${block}\nafter\n`);
			await selectBlock(page, 0);
			await page.keyboard.press(key);
			expect(await body(page)).toBe('after\n');
		}
	}
});

test('Backspace removes a collapsible section on the first line and keeps its text', async ({ page }) => {
	const open = (summary: string, text: string) => `<details open><summary>${summary}</summary><p>${text}</p></details>`;
	const saved = await load(page, `${open('Sum', 'body')}\n\nafter\n`);
	// From the start of the body the caret steps to the end of the summary, nothing changes.
	await caretAtBlock(page, 1);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe(saved);
	await page.keyboard.insertText('X');
	expect(await body(page)).toBe(saved.replace('Sum', 'SumX'));
	// At the start of the summary the section is unwrapped.
	await load(page, `${section}\n\nafter\n`);
	await caretAtBlock(page, 0);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('Sum\n\nbody\n\nafter\n');
	// A section with nothing in it is removed, from its body and from its summary.
	for (const block of [1, 0]) {
		await load(page, `${open('', '')}\n\nafter\n`);
		await caretAtBlock(page, block);
		await page.keyboard.press('Backspace');
		expect(await body(page)).toBe('<!-- -->\nafter\n');
		await page.keyboard.insertText('X');
		expect(await body(page)).toBe('X\n\nafter\n');
	}
});

test('Backspace below a collapsible section selects it, the next one removes it', async ({ page }) => {
	const saved = await load(page, `${section}\n\nafter\n`);
	await caretAtBlock(page, 2);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe(saved);
	await expect(page.locator('[data-type="details"].ProseMirror-selectednode')).toHaveCount(1);
	await page.keyboard.press('Backspace');
	expect(await body(page)).toBe('after\n');
});
