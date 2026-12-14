import { expect, test, type Page } from '@playwright/test';

// Opening a note in the rich editor and saving it must never delete text. Each case is loaded
// into the real editor and the Markdown a save would write is read back, three times over.

test.beforeEach(async ({ page }) => {
	await page.goto('/?fixture=roundtrip');
	await page.waitForFunction(() => (window as any).roundTripFixture?.ready());
});

const rich = (page: Page, markdown: string): Promise<string> =>
	page.evaluate((content) => (window as any).roundTripFixture.rich(content), markdown);

const FENCE = '```';

test('a note that is one fenced code block is saved unchanged', async ({ page }) => {
	for (const note of [
		`${FENCE}\nplain code\n\n  indented\n${FENCE}\n`,
		`${FENCE}cpp\n#include <iostream>\n#include <map>\nint main() { List<object> a; return 0; }\n${FENCE}\n`,
		`${FENCE}html\n<!DOCTYPE html>\n<html>\n<head><title>T</title><script>x()</script></head>\n</html>\n${FENCE}\n`,
		`${FENCE}\n\tTabbed\n\t\tDouble\n${FENCE}\n`,
		`${FENCE}\`\n${FENCE}\ninner\n${FENCE}\n${FENCE}\`\n`,
	]) {
		expect(await rich(page, note)).toBe(note);
	}
});

test('tilde, nested and unclosed fences keep every line of code', async ({ page }) => {
	expect(await rich(page, '~~~\ntilde code\n<b>x</b>\n~~~\n')).toBe(`${FENCE}\ntilde code\n<b>x</b>\n${FENCE}\n`);
	expect(await rich(page, `~~~python\nprint("${FENCE}")\n${FENCE}\nstill\n~~~\n`))
		.toBe(`${FENCE}\`python\nprint("${FENCE}")\n${FENCE}\nstill\n${FENCE}\`\n`);
	expect(await rich(page, `${FENCE}js\nunclosed fence\n\nmore <div> lines\n# not heading\n`))
		.toBe(`${FENCE}js\nunclosed fence\n\nmore <div> lines\n# not heading\n${FENCE}\n`);
});

test('unfenced code that opens with a tag is saved line for line, however often', async ({ page }) => {
	for (const note of [
		'<script>\nlet a = *b* + _c_;\n\nif (a<b && c>d) alert("<p>hi</p>");\n</script>\n\nafter *em*\n',
		'<style>\nbody { color: red; }\n\nmore\n\nnever closed\n',
		'<?php\necho "<p>hi</p>";\n$a = $b + $c;\n?>\n',
		'<?php\necho "x";\n\n$never = "closed";\n',
		'<root>\n<b>x</b> *y* _z_ \\ back\n</root>\n',
		'<head>\n<meta charset="utf-8">\n<link rel="stylesheet" href="a.css">\n<title>T</title>\n</head>\n',
		'<iframe src="x"></iframe>\n<svg><path d="M0 0"/></svg>\n<form><input name="a"><button>b</button></form>\n<textarea>\nabc\n</textarea>\n',
		'<!-- unclosed comment\n\ntext after\n',
	]) {
		const once = await rich(page, note);
		expect(once).toBe(note);
		expect(await rich(page, once)).toBe(note);
	}
});

test('angle brackets in unfenced code never take the following text with them', async ({ page }) => {
	for (const note of [
		'List<object> items = new List<object>();\n\nsecond paragraph\n\n- list\n',
		'text with <textarea> unclosed\n\nnext para\n\n# Heading\n',
		'- item <select> a\n- <option>x\n\n> <title>\n> quoted\n',
		'x <!DOCTYPE html> y <?pi a?> z <![CDATA[q]]> w\n',
	]) {
		const once = await rich(page, note);
		expect(once).toBe(note);
		expect(await rich(page, once)).toBe(note);
	}
});

test('a list is followed by exactly one blank line in source view (issue #277)', async ({ page }) => {
	const reported = '### Ежеквартальное\n\n- [ ] Задача номер раз. due:2026-10-19\n\n- Задача номер два.\n'
		+ '    - [ ] за 3-й квартал 2026 года. due:2026-12-07\n    - [ ] за 4-й квартал 2026 года. due:2027-03-05\n'
		+ '    - [ ] за 3-й квартал 2027 года. due:2027-12-06\n\n### Полгода и реже\n';
	for (const note of [
		reported,
		'- a\n    - b\n        - c\n\n### H\n',
		'1. a\n    - [ ] b\n\ntext\n',
		'> - a\n>     - b\n\n### H\n',
		'> - a\n> - b\n>\n> after\n\n### H\n',
		'- a\n\n    > - q\n\n### H\n',
		'> [!note] T\n> - a\n>     - b\n\n### H\n',
	]) {
		expect(await rich(page, note)).toBe(note);
		expect(await page.evaluate(() => (window as any).roundTripFixture.source())).toBe(note);
	}
});

test('no word of an unfenced code note is deleted', async ({ page }) => {
	const words = (text: string) => [...new Set(text.match(/[A-Za-z0-9]+/g) ?? [])];
	for (const note of [
		'#include <iostream>\n#include <map>\n#include <string>\nusing namespace std;\n\ntemplate <typename T>\nint main() {\n    map<int, string> v;\n    for (int i = 0; i < 10; i++) { v[i] = "x"; }\n    cout << "hi" << endl;\n    return 0;\n}\n',
		'<!DOCTYPE html>\n<html>\n<head>\n  <title>Test</title>\n  <script>\n    var a = 1 < 2;\n  </script>\n  <style>\n    body { color: red; }\n  </style>\n</head>\n<body>\n  <p>Hello</p>\n</body>\n</html>\n',
		'<?xml version="1.0"?>\n<root>\n  <item id="1">A</item>\n  <item id="2">B</item>\n</root>\n',
		'#!/bin/bash\n# comment\nset -e\nfor f in *.txt; do\n  echo "$f" > /dev/null\ndone\n\nif [ -z "$1" ]; then\n    exit 1\nfi\n',
		'<template>\n  <div>{{ msg }}</div>\n</template>\n\n<script setup>\nconst msg = "x"\n</script>\n',
		'const x = a < b && c > d;\nlet y = <Foo bar="1" />;\nfunction g<T>(a: T): Array<T> { return [a]; }\n',
		'<select><option>one</option></select>\n<object data="x"></object>\n<noscript>ns</noscript>\n',
	]) {
		const once = await rich(page, note);
		const twice = await rich(page, once);
		for (const saved of [once, twice]) {
			expect(words(note).filter((word) => !saved.includes(word)), note).toEqual([]);
		}
	}
});
