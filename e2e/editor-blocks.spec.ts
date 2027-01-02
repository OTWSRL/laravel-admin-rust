// The editor's buttons for a table, a code sample and a note. Themes are written against the HTML they write, and the filter
// lets exactly that through for someone whose HTML is filtered. So it is compared to the letter here, in each engine, as the
// README gives it ("Tables, code samples and notes").

import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';
import type { Editor } from 'tinymce';
import { PASSWORD } from '../playwright.config';
import { save } from './saves';

/** Names no other engine's run left behind: what is saved is kept while the server runs. */
const run = Date.now().toString(36);

/** The Visual tab's text: TinyMCE keeps it in a frame of its own. */
const frameOf = (page: Page) => page.frameLocator('iframe.tox-edit-area__iframe');
const visualOf = (page: Page) => frameOf(page).locator('body');
/** The Text tab's box. */
const sourceOf = (page: Page) => page.locator('textarea.admin-editor-source');
const tool = (page: Page, name: string) => page.locator('.admin-editor .tox-toolbar').getByRole('button', { name, exact: true });

async function openEditor(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await page.goto('/admin/notes/new');
    await expect(visualOf(page)).toBeVisible();
}

/** What the text is now, as it would be saved: what the Text tab shows. */
async function written(page: Page) {
    await page.getByRole('tab', { name: 'Text' }).click();
    const html = await sourceOf(page).inputValue();
    await page.getByRole('tab', { name: 'Visual' }).click();

    return html;
}

/** Another text in the editor, typed in its Text tab. */
async function write(page: Page, html: string) {
    await page.getByRole('tab', { name: 'Text' }).click();
    await sourceOf(page).fill(html);
    await page.getByRole('tab', { name: 'Visual' }).click();
}

/** Puts the cursor into a piece of the text, so far into it, or selects from there to another. */
async function select(page: Page, from: [string, number], to = from) {
    // The mouse brings the keyboard into the text, in every engine.
    await visualOf(page).click({ position: { x: 3, y: 3 } });
    await page.evaluate(
        ([from, to]) => {
            const editor = (window as unknown as { tinymce: { activeEditor: Editor } }).tinymce.activeEditor;
            const range = editor.dom.createRng();
            const place = ([piece, at]: [string, number]): [Text, number] => {
                const walk = editor.getDoc().createTreeWalker(editor.getBody(), NodeFilter.SHOW_TEXT);
                while (walk.nextNode()) {
                    const text = walk.currentNode as Text;
                    if (text.data.includes(piece)) return [text, text.data.indexOf(piece) + at];
                }
                throw new Error(`nothing in the text says "${piece}"`);
            };
            range.setStart(...place(from));
            range.setEnd(...place(to));
            editor.selection.setRng(range);
        },
        [from, to] as [[string, number], [string, number]],
    );
}

/** Chooses from the menu of a button. */
async function choose(page: Page, button: string, name: string) {
    await tool(page, button).click();
    await page.locator('.tox-menu').getByText(name, { exact: true }).click();
    await expect(page.locator('.tox-menu')).toHaveCount(0);
}

/** The window a code sample is written in. */
const windowOf = (page: Page) => page.getByRole('dialog', { name: 'Code sample' });

async function sample(page: Page, { language, file, code }: { language?: string; file?: string; code?: string }) {
    const dialog = windowOf(page);
    await expect(dialog).toBeVisible();
    if (language !== undefined) await dialog.getByLabel('Language').selectOption(language);
    if (file !== undefined) await dialog.getByLabel('File name (optional)').fill(file);
    if (code !== undefined) await dialog.getByLabel('Code', { exact: true }).fill(code);
    await dialog.getByRole('button', { name: 'Save' }).click();
    await expect(dialog).toHaveCount(0);
}

test('the README gives to whoever makes a theme what the three buttons write', async ({ page }) => {
    const part = readFileSync('README.md', 'utf8').split('#### Tables, code samples and notes')[1]!;
    // Its empty lines are for whoever reads it there.
    const given = part.split('```html\n')[1]!.split('```')[0]!.trim().replaceAll('\n\n', '\n');
    await openEditor(page);
    await visualOf(page).click();
    await tool(page, 'Table').click();
    await page.getByRole('button', { name: '2 columns, 2 rows' }).click();
    for (const cell of ['Name', 'What it is', 'One', 'The first']) {
        if (cell !== 'Name') await page.keyboard.press('Tab');
        await page.keyboard.type(cell);
    }
    await page.keyboard.press('ArrowDown');
    await tool(page, 'Insert/edit code sample').click();
    await sample(page, { language: 'rust', code: 'let a = "<b>";' });
    await tool(page, 'Insert/edit code sample').click();
    await sample(page, { file: 'src/main.rs', code: 'let a = 1;' });
    await page.keyboard.press('Enter');
    await choose(page, 'Note', 'Tip');
    await page.keyboard.type('Read this.');
    await page.keyboard.press('Enter');
    await page.keyboard.type('More.');
    expect(await written(page)).toBe(given);
});

test('a table is drawn from a grid, with a row that names its columns, and its menu changes it', async ({ page }) => {
    await openEditor(page);
    await visualOf(page).click();
    await page.keyboard.type('Before');
    await page.keyboard.press('Enter');
    await tool(page, 'Table').click();
    await page.getByRole('button', { name: '2 columns, 2 rows' }).click();
    for (const cell of ['Name', 'What it is', 'One', 'The first']) {
        if (cell !== 'Name') await page.keyboard.press('Tab');
        await page.keyboard.type(cell);
    }
    // Below it is the line it was drawn on.
    await page.keyboard.press('ArrowDown');
    await page.keyboard.type('After');
    const table = [
        '<table>',
        '<thead>',
        '<tr>',
        '<th scope="col">Name</th>',
        '<th scope="col">What it is</th>',
        '</tr>',
        '</thead>',
        '<tbody>',
        '<tr>',
        '<td>One</td>',
        '<td>The first</td>',
        '</tr>',
        '</tbody>',
        '</table>',
    ].join('\n');
    expect(await written(page)).toBe(`<p>Before</p>\n${table}\n<p>After</p>`);

    // In a table the button looks pressed, and offers what can be done with it.
    await select(page, ['One', 1]);
    await expect(tool(page, 'Table')).toHaveClass(/tox-tbtn--enabled/);
    // Nothing is there to draw it or a column wider with, which would write a width on it.
    await visualOf(page).getByText('The first').hover();
    await expect(frameOf(page).locator('.mce-resizehandle, [class*=resizer-bar]')).toHaveCount(0);
    await choose(page, 'Table', 'Insert row after');
    await select(page, ['What', 1]);
    await choose(page, 'Table', 'Insert column before');
    const more = table
        .replace('<th scope="col">What', '<th scope="col">\u00a0</th>\n<th scope="col">What')
        .replace('<td>The', '<td>\u00a0</td>\n<td>The')
        .replace('</tr>\n</tbody>', `</tr>\n<tr>\n${'<td>\u00a0</td>\n'.repeat(3)}</tr>\n</tbody>`);
    expect(await written(page)).toBe(`<p>Before</p>\n${more}\n<p>After</p>`);

    await select(page, ['One', 1]);
    await choose(page, 'Table', 'Delete row');
    await select(page, ['Name', 1]);
    await page.keyboard.press('Tab');
    await choose(page, 'Table', 'Delete column');
    await select(page, ['Name', 1]);
    await choose(page, 'Table', 'Header row');
    const plain = ['<table>', '<tbody>', '<tr>', '<td>Name</td>', '<td>What it is</td>', '</tr>', '<tr>', '<td>\u00a0</td>', '<td>\u00a0</td>'];
    expect(await written(page)).toBe(`<p>Before</p>\n${[...plain, '</tr>', '</tbody>', '</table>'].join('\n')}\n<p>After</p>`);

    // Cells that are selected with the mouse become one, and that one becomes two again.
    await write(page, table);
    const middle = async (text: string): Promise<[number, number]> => {
        const cell = (await visualOf(page).getByText(text, { exact: true }).boundingBox())!;
        return [cell.x + cell.width / 2, cell.y + cell.height / 2];
    };
    await page.mouse.move(...(await middle('One')));
    await page.mouse.down();
    await page.mouse.move(...(await middle('The first')), { steps: 8 });
    await page.mouse.up();
    await choose(page, 'Table', 'Merge cells');
    await expect(visualOf(page).locator('td')).toHaveAttribute('colspan', '2');
    await choose(page, 'Table', 'Split cell');
    await choose(page, 'Table', 'Insert row after');
    expect(await written(page)).toBe(
        table
            .replace('<td>One</td>\n<td>The first</td>', '<td>One<br>The first</td>\n<td>\u00a0</td>')
            .replace('</tr>\n</tbody>', '</tr>\n<tr>\n<td>\u00a0</td>\n<td>\u00a0</td>\n</tr>\n</tbody>'),
    );

    await write(page, `<p>Before</p>\n${table}\n<p>After</p>`);
    await select(page, ['Name', 1]);
    await choose(page, 'Table', 'Delete table');
    expect(await written(page)).toBe('<p>Before</p>\n<p>After</p>');
    await expect(tool(page, 'Table')).not.toHaveClass(/tox-tbtn--enabled/);
});

test('a code sample is written in a window of its own, and is one thing in the text', async ({ page }) => {
    await openEditor(page);
    await visualOf(page).click();
    await page.keyboard.type('Before');
    await page.keyboard.press('Enter');
    await tool(page, 'Insert/edit code sample').click();

    // The window lies over the whole page, the admin's menu and its bar too: both are behind what it is shown on.
    await expect(windowOf(page)).toBeVisible();
    const covered = ['#adminmenu', '#wpadminbar'].map((name) =>
        page.locator(name).evaluate((one) => {
            const { left, top } = one.getBoundingClientRect();
            return document.elementFromPoint(left + 20, top + 20)?.closest('.tox-dialog-wrap') !== null;
        }),
    );
    expect(await Promise.all(covered)).toEqual([true, true]);
    const code = 'fn main() {\n\tlet a = "<b>" && \'1\';\n\n    done();\n}';
    await sample(page, { language: 'rust', file: ' src/main.rs ', code: `${code}\n\n` });
    // It is written on behind the sample.
    await page.keyboard.type('After');

    const named = (language: string, text: string) =>
        [
            '<figure class="code">',
            '<figcaption>src/main.rs</figcaption>',
            `<pre><code${language ? ` class="language-${language}"` : ''}>${text}</code></pre>`,
            '</figure>',
        ].join('\n');
    const text = 'fn main() {\n\tlet a = "&lt;b&gt;" &amp;&amp; \'1\';\n\n    done();\n}';
    expect(await written(page)).toBe(`<p>Before</p>\n${named('rust', text)}\n<p>After</p>`);

    // Opened again it says what it is, and is saved as it was while nothing is changed.
    const figure = visualOf(page).locator('figure');
    await figure.dblclick();
    await expect(windowOf(page).getByLabel('Language')).toHaveValue('rust');
    await expect(windowOf(page).getByLabel('File name (optional)')).toHaveValue('src/main.rs');
    await expect(windowOf(page).getByLabel('Code', { exact: true })).toHaveValue(code);
    await sample(page, {});
    expect(await written(page)).toBe(`<p>Before</p>\n${named('rust', text)}\n<p>After</p>`);

    await figure.click();
    await expect(tool(page, 'Insert/edit code sample')).toHaveAttribute('aria-pressed', 'true');
    await page.keyboard.type('x');
    await tool(page, 'Insert/edit code sample').click();
    await sample(page, { language: '', code: 'done();' });
    expect(await written(page)).toBe(`<p>Before</p>\n${named('', 'done();')}\n<p>After</p>`);

    // Without a file it is the sample alone, and the next one begins with the language of the last.
    await figure.dblclick();
    await sample(page, { language: 'toml', file: '', code: '[a]' });
    await select(page, ['After', 5]);
    await tool(page, 'Insert/edit code sample').click();
    await expect(windowOf(page).getByLabel('Language')).toHaveValue('toml');
    await sample(page, { code: 'b = 1' });
    const two = '<p>Before</p>\n<pre><code class="language-toml">[a]</code></pre>\n<p>After</p>\n<pre><code class="language-toml">b = 1</code></pre>';
    expect(await written(page)).toBe(two);

    // One without a text is none. Closed without saving, the window changes nothing.
    await visualOf(page).locator('pre').first().dblclick();
    await windowOf(page).getByLabel('Code', { exact: true }).fill('');
    await windowOf(page).getByRole('button', { name: 'Cancel' }).click();
    expect(await written(page)).toBe(two);
    await visualOf(page).locator('pre').first().dblclick();
    await sample(page, { code: ' \n' });
    expect(await written(page)).toBe(two.replace('<pre><code class="language-toml">[a]</code></pre>\n', ''));
});

test('a code sample is made of what is selected, and goes and comes like any other thing in the text', async ({ page }) => {
    await openEditor(page);
    // Code that came in as paragraphs has a line to each.
    await write(page, '<p>let a = 1;</p>\n<p>let b = 2;</p>\n<p>After</p>');
    await select(page, ['let a', 0], ['let b = 2;', 10]);
    await tool(page, 'Insert/edit code sample').click();
    await expect(windowOf(page).getByLabel('Code', { exact: true })).toHaveValue('let a = 1;\nlet b = 2;');
    await sample(page, {});
    const text = '<pre><code>let a = 1;\nlet b = 2;</code></pre>\n<p>After</p>';
    expect(await written(page)).toBe(text);

    // Enter on a chosen one goes on below it. Backspace takes it out, and it can be had back.
    await visualOf(page).locator('pre').first().click();
    await page.keyboard.press('Enter');
    await page.keyboard.type('Between');
    expect(await written(page)).toBe(text.replace('\n<p>After', '\n<p>Between</p>\n<p>After'));
    await visualOf(page).locator('pre').first().click();
    await page.keyboard.press('Backspace');
    await expect(visualOf(page).locator('pre')).toHaveCount(0);
    await page.keyboard.press('ControlOrMeta+z');
    await expect(visualOf(page).locator('pre').first()).toHaveText('let a = 1;\nlet b = 2;');
    expect(await written(page)).toBe(text.replace('\n<p>After', '\n<p>Between</p>\n<p>After'));

    // It is dragged like a picture, and is the same thing where it lies then: its window knows the name of its file.
    const named = '<figure class="code">\n<figcaption>a.rs</figcaption>\n<pre><code class="language-rust">a</code></pre>\n</figure>';
    await write(page, `<p>Before</p>\n<p>Between</p>\n${named}\n<p>After</p>`);
    const from = (await visualOf(page).locator('figure pre').boundingBox())!;
    const to = (await visualOf(page).getByText('Before', { exact: true }).boundingBox())!;
    await page.mouse.move(from.x + 60, from.y + 20);
    await page.mouse.down();
    await page.mouse.move(from.x + 80, from.y + 10, { steps: 5 });
    await page.mouse.move(to.x + 60, to.y + to.height - 2, { steps: 12 });
    await page.mouse.up();
    await expect(visualOf(page).locator('figure + p')).toHaveText('Between');
    await visualOf(page).locator('figure code').first().dblclick();
    await expect(windowOf(page).getByLabel('File name (optional)')).toHaveValue('a.rs');
    await sample(page, { file: 'b <i>&.rs' });
    expect(await written(page)).toBe(`<p>Before</p>\n${named.replace('a.rs', 'b &lt;i&gt;&amp;.rs')}\n<p>Between</p>\n<p>After</p>`);

    // Below one that ends the text there is no line to go to, and it is written on all the same.
    for (const [what, below] of [
        [
            'the arrow',
            async () => {
                await visualOf(page).locator('pre').first().click();
                await page.keyboard.press('ArrowDown');
            },
        ],
        [
            'the mouse',
            async () => {
                const frame = (await page.locator('iframe.tox-edit-area__iframe').boundingBox())!;
                await page.mouse.click(frame.x + 200, frame.y + frame.height - 40);
            },
        ],
    ] as const) {
        await write(page, '<p>Before</p>\n<pre><code>a</code></pre>');
        await below();
        await page.keyboard.type(what);
        expect(await written(page)).toBe(`<p>Before</p>\n<pre><code>a</code></pre>\n<p>${what}</p>`);
    }

    // Preformatted text becomes one where the cursor stands in it.
    await write(page, '<pre>one\ntwo</pre>\n<p>After</p>');
    await select(page, ['two', 1]);
    await tool(page, 'Insert/edit code sample').click();
    await expect(windowOf(page).getByLabel('Code', { exact: true })).toHaveValue('one\ntwo');
    await sample(page, { language: 'sh' });
    expect(await written(page)).toBe('<pre><code class="language-sh">one\ntwo</code></pre>\n<p>After</p>');
});

test('a note is put round what is selected, begins with the word for what it is, and is taken off again', async ({ page }) => {
    await openEditor(page);
    await visualOf(page).click();
    await choose(page, 'Note', 'Tip');
    await page.keyboard.type('Read this.');
    await page.keyboard.press('Enter');
    await page.keyboard.type('More.');
    // Enter on an empty line leaves it, as it leaves a quote.
    await page.keyboard.press('Enter');
    await page.keyboard.press('Enter');
    await page.keyboard.type('After');
    const tip = '<aside class="note is-tip">\n<p><strong>Tip:</strong> Read this.</p>\n<p>More.</p>\n</aside>\n<p>After</p>';
    expect(await written(page)).toBe(tip);

    // Another kind has another word and another class, and the cursor stays where it was.
    await select(page, ['More.', 2]);
    await expect(tool(page, 'Note')).toHaveClass(/tox-tbtn--enabled/);
    await choose(page, 'Note', 'Warning');
    await page.keyboard.type('[1]');
    const warning = tip.replace('is-tip', 'is-warning').replace('Tip:', 'Warning:').replace('More.', 'Mo[1]re.');
    expect(await written(page)).toBe(warning);
    await select(page, ['Read this.', 10]);
    await choose(page, 'Note', 'Note');
    await page.keyboard.type('[2]');
    expect(await written(page)).toBe(
        '<aside class="note">\n<p><strong>Note:</strong> Read this.[2]</p>\n<p>Mo[1]re.</p>\n</aside>\n<p>After</p>',
    );
    await choose(page, 'Note', 'Remove note');
    await page.keyboard.type('[3]');
    const bare = '<p>Read this.[2][3]</p>\n<p>Mo[1]re.</p>\n<p>After</p>';
    expect(await written(page)).toBe(bare);

    // Round two paragraphs that are selected. A paragraph that says the word already isn't given it twice.
    await select(page, ['Read', 1], ['re.', 1]);
    await choose(page, 'Note', 'Warning');
    expect(await written(page)).toBe(
        '<aside class="note is-warning">\n<p><strong>Warning:</strong> Read this.[2][3]</p>\n<p>Mo[1]re.</p>\n</aside>\n<p>After</p>',
    );
    await write(page, '<p><strong>Note</strong>: bring a <em>towel</em>.</p>');
    await select(page, ['bring', 1]);
    await choose(page, 'Note', 'Note');
    expect(await written(page)).toBe('<aside class="note">\n<p><strong>Note:</strong> bring a <em>towel</em>.</p>\n</aside>');

    // In a list and in a cell it stands in the item and in the cell.
    await write(page, '<ul>\n<li>One</li>\n<li>Two</li>\n</ul>');
    await select(page, ['Two', 1]);
    await choose(page, 'Note', 'Tip');
    expect(await written(page)).toBe(
        '<ul>\n<li>One</li>\n<li>\n<aside class="note is-tip">\n<p><strong>Tip:</strong> Two</p>\n</aside>\n</li>\n</ul>',
    );
    await write(page, '<table>\n<tbody>\n<tr>\n<td>One <strong>more</strong></td>\n</tr>\n</tbody>\n</table>');
    await select(page, ['One', 1]);
    await choose(page, 'Note', 'Tip');
    expect(await written(page)).toBe(
        '<table>\n<tbody>\n<tr>\n<td>\n<aside class="note is-tip">\n<p><strong>Tip:</strong> One <strong>more</strong></p>\n</aside>\n</td>\n</tr>\n</tbody>\n</table>',
    );
});

/** What Markdown writes for a page of a handbook, and what the three buttons write, one below the other. */
const HANDBOOK = [
    '<h2>Install</h2>',
    '<p>First this.</p>',
    // Markdown ends a sample with a line end, and its languages are more than the window offers.
    '<pre><code class="language-sh">cargo add admin\ncargo run -- migrate\n</code></pre>',
    '<pre><code class="language-zig">const once = true;\n\tif (a &lt; b &amp;&amp; c) onload = "x";\n</code></pre>',
    '<pre><code>plain\n\n  text</code></pre>',
    '<figure class="code">',
    '<figcaption>src/a &amp; b.rs</figcaption>',
    '<pre><code class="language-rust">let onclick = 1;</code></pre>',
    '</figure>',
    '<table>',
    '<thead>',
    '<tr>',
    '<th>Name</th>',
    '<th scope="col">What</th>',
    '</tr>',
    '</thead>',
    '<tbody>',
    '<tr>',
    '<th scope="row"><code>a</code></th>',
    '<td>A <a href="/x">link</a></td>',
    '</tr>',
    '</tbody>',
    '</table>',
    '<aside class="note is-warning">',
    '<p><strong>Warning:</strong> Mind this.</p>',
    '<pre><code class="language-rust">in_a_note();</code></pre>',
    '</aside>',
    '<p>Last.</p>',
].join('\n');

test('a text that has them stays as it was, to the letter, whatever else is changed in it', async ({ page }) => {
    await openEditor(page);
    await page.getByLabel('Title').fill(`Handbook ${run}`);
    await write(page, HANDBOOK);
    // `let onclick = 1` is a line of code and no handler, so this is no text for the Text tab.
    await expect(page.locator('.admin-editor-note')).toBeHidden();
    await expect(visualOf(page).locator('pre')).toHaveCount(5);
    // Each sample is one thing, and so is the one with the name of its file, though others without one stand above it.
    await visualOf(page).locator('figure.code code').dblclick();
    await expect(windowOf(page).getByLabel('File name (optional)')).toHaveValue('src/a & b.rs');
    await expect(windowOf(page).getByLabel('Code', { exact: true })).toHaveValue('let onclick = 1;');
    await windowOf(page).getByRole('button', { name: 'Cancel' }).click();
    await select(page, ['First this.', 11]);
    await page.keyboard.type(' And that.');
    const now = HANDBOOK.replace('First this.', 'First this. And that.');
    expect(await written(page)).toBe(now);

    await save(page, 'Save Draft');
    await expect(page.getByRole('status')).toHaveText('Note added.');
    await page.getByRole('link', { name: `Edit Handbook ${run}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    // It opens where it is written, and is as it was saved: looked at alone, and with another word in it.
    await expect(visualOf(page).locator('figure.code')).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Visual' })).toHaveAttribute('aria-selected', 'true');
    expect(await written(page)).toBe(now);
    await select(page, ['Last.', 5]);
    await page.keyboard.type(' Really.');
    expect(await written(page)).toBe(now.replace('Last.', 'Last. Really.'));
    await save(page, 'Save Draft');
});

test('what is typed right below a sample changes nothing beside it', async ({ page }) => {
    await openEditor(page);
    // TinyMCE has a no-break space behind the first word here, if nobody looks after it.
    for (const word of ['<code>admin</code>', '<strong>It</strong>', '<a href="/x">This</a>']) {
        const html = `<pre><code>a</code></pre>\n<p>${word} is there.</p>\n<p>See ${word}</p>\n<pre><code>b</code></pre>`;
        await write(page, html);
        await select(page, [' is there.', 10]);
        await page.keyboard.type(' Use it.');
        await select(page, ['See ', 3]);
        await page.keyboard.type('n');
        const now = html.replace('there.', 'there. Use it.').replace('See ', 'Seen ');
        expect(await written(page)).toBe(now);
        // A space that is typed there is a plain one too, and what comes next stands behind it.
        await select(page, ['Seen ', 4]);
        await page.keyboard.type(' by');
        expect(await written(page)).toBe(now.replace('Seen ', 'Seen by '));
    }
});

test('what somebody else wrote around a sample stays text, and keeps what it has', async ({ page }) => {
    await openEditor(page);
    const sample = '<pre><code>in here</code></pre>';
    const others = [
        '<pre>plain</pre>',
        '<pre class="wp-block"><code>a class of its own</code></pre>',
        '<pre><code class="hljs language-rust">two classes</code></pre>',
        '<pre><code>with <strong>more</strong> in it</code></pre>',
        '<pre><code>two</code><code>samples</code></pre>',
        '<figure class="code"><img src="/brand/logo.svg" alt="A picture"></figure>',
        // A figure that isn't ours round a sample that is: the window would take away what makes it another.
        `<figure>\n<figcaption>no class</figcaption>\n${sample}\n</figure>`,
        `<figure class="code wide">\n<figcaption>another class</figcaption>\n${sample}\n</figure>`,
        `<figure class="code">\n<figcaption>a <em>name</em> with more in it</figcaption>\n${sample}\n</figure>`,
        `<figure class="code">\n<figcaption class="left">a name with a class</figcaption>\n${sample}\n</figure>`,
        `<figure class="code">\n<figcaption>two in one</figcaption>\n${sample}\n${sample}\n</figure>`,
        `<figure class="code">\n${sample}\n<figcaption>the name below it</figcaption>\n</figure>`,
    ];
    for (const html of others) {
        await write(page, `${html}\n<p>After</p>`);
        await expect(visualOf(page).locator('pre[contenteditable=false]'), html).toHaveCount(html.split(sample).length - 1);
        await expect(visualOf(page).locator('figure[contenteditable=false]'), html).toHaveCount(0);
        await select(page, ['After', 5]);
        await page.keyboard.type('wards');
        expect((await written(page)).replaceAll('\n', '')).toBe(`${html}<p>Afterwards</p>`.replaceAll('\n', ''));
    }
});

test('a figure that holds very many samples is opened in a time that grows with them, and no faster', async ({ page }) => {
    test.setTimeout(120_000);
    await openEditor(page);
    // Somebody whose HTML is filtered may write this, and whoever edits it next has it opened.
    const took = (samples: number) =>
        page.evaluate((samples) => {
            const { parser } = (window as unknown as { tinymce: { activeEditor: Editor } }).tinymce.activeEditor;
            const html = `<figure class="code"><figcaption>a</figcaption>${'<pre>x</pre>'.repeat(samples)}</figure>`;
            const times = [1, 2, 3].map(() => {
                const began = performance.now();
                parser.parse(html);
                return performance.now() - began;
            });
            return Math.min(...times);
        }, samples);
    const [some, more] = [await took(4_000), await took(16_000)];
    // Four times as many take four times as long. Looked through once for each of them it would be ten to sixteen times.
    expect(more / some, `${some} ms and ${more} ms`).toBeLessThan(7);
});

test('all three are used by the keys alone', async ({ page, browserName }) => {
    // While the keyboard is in a frame, this browser's test build refuses it to the page around it: on a page of ten lines too.
    test.skip(browserName === 'firefox', 'the build of Firefox that is tested with takes no focus out of a frame');
    await openEditor(page);
    const go = async (name: string) => {
        await page.keyboard.press('Alt+F10');
        const button = tool(page, name);
        for (let step = 0; step < 20 && !(await button.evaluate((one) => one === document.activeElement)); step += 1) {
            await page.keyboard.press('ArrowRight');
        }
        await expect(button).toBeFocused();
        await page.keyboard.press('Enter');
    };
    await visualOf(page).click();
    await page.keyboard.type('Before');
    await page.keyboard.press('Enter');
    await go('Table');
    await expect(page.getByRole('button', { name: '1 columns, 1 rows' })).toBeFocused();
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await page.keyboard.type('Name');
    await page.keyboard.press('Tab');
    await page.keyboard.type('One');
    await page.keyboard.press('ArrowDown');

    await go('Insert/edit code sample');
    const dialog = windowOf(page);
    await expect(dialog.getByLabel('Language')).toBeFocused();
    await page.keyboard.type('rus');
    await page.keyboard.press('Tab');
    await expect(dialog.getByLabel('File name (optional)')).toBeFocused();
    await page.keyboard.press('Tab');
    await page.keyboard.type('a();');
    await page.keyboard.press('Tab');
    await page.keyboard.press('Tab');
    await expect(dialog.getByRole('button', { name: 'Save' })).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(dialog).toHaveCount(0);

    // The cursor is behind the sample: one step back chooses it, and Escape closes its window again.
    await page.keyboard.press('ArrowLeft');
    await go('Insert/edit code sample');
    await expect(dialog.getByLabel('Code', { exact: true })).toHaveValue('a();');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await page.keyboard.press('Enter');
    await go('Note');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await page.keyboard.type('Mind.');
    expect(await written(page)).toBe(
        [
            '<p>Before</p>',
            '<table>\n<thead>\n<tr>\n<th scope="col">Name</th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td>One</td>\n</tr>\n</tbody>\n</table>',
            '<pre><code class="language-rust">a();</code></pre>',
            '<aside class="note is-warning">\n<p><strong>Warning:</strong> Mind.</p>\n</aside>',
        ].join('\n'),
    );
});

test('a text that nobody may change opens no window and takes no key', async ({ page }) => {
    await openEditor(page);
    // The form's data says the text can't be changed, as a resource's `.disabled()` would.
    await page.goto('/admin/notes');
    const text = '<p>Before</p>\n<pre><code>a</code></pre>';
    await page.route('**/admin/notes/new', async (route) => {
        const form = new URL('/admin/notes/new', route.request().url()).href;
        const answer = await route.fetch({ headers: { ...route.request().headers(), referer: form } });
        const data = await answer.json();
        for (const field of data.props.fields) if (field.key === 'body') field.disabled = true;
        data.props.values.body = text;
        await route.fulfill({ response: answer, json: data });
    });
    await page.getByRole('link', { name: 'Add Note' }).first().click();
    const sample = visualOf(page).locator('pre').first();
    await expect(sample).toBeVisible();
    // The three are off, and grey like every other button.
    const ink = (name: string) => tool(page, name).evaluate((one) => [...one.querySelectorAll('svg')].map((icon) => getComputedStyle(icon).fill));
    const [grey] = await ink('Bold');
    for (const name of ['Table', 'Insert/edit code sample', 'Note']) {
        await expect(tool(page, name)).toBeDisabled();
        for (const color of await ink(name)) expect(color).toBe(grey);
    }
    await sample.click();
    await page.keyboard.press('Enter');
    await page.keyboard.press('Backspace');
    await page.keyboard.type('x');
    await sample.dblclick();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    expect(await written(page)).toBe(text);
});
