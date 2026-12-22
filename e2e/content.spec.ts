import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** A title no earlier run of these tests left behind: the notes are kept while the server runs. */
const run = Date.now().toString(36);

/** Saves the form and waits for the save's own answer and the page it leads to. */
async function save(page: Page, button: string) {
    const answered = page.waitForResponse((response) => ['POST', 'PUT'].includes(response.request().method()));
    await page.getByRole('button', { name: button }).click();
    const answer = await answered;
    await answer.request().redirectedTo()?.response();
}

test('formatted text is written in an editor like the classic one, and only its form fetches the editor', async ({ page }) => {
    const scripts: string[] = [];
    page.on('request', (request) => {
        if (request.resourceType() === 'script') scripts.push(new URL(request.url()).pathname);
    });
    await signIn(page);
    // Nothing so far has fetched the editor: not the sign-in, not the dashboard, not a list, not another form.
    await page.goto('/admin/notes');
    await expect(page.getByRole('heading', { name: 'Notes', level: 1 })).toBeVisible();
    await page.goto('/admin/users/new');
    await expect(page.getByRole('heading', { name: 'Add User', level: 1 })).toBeVisible();
    expect(scripts.filter((path) => path.endsWith('/editor.js'))).toEqual([]);

    await page.goto('/admin/notes/new');
    await expect(page.getByRole('heading', { name: 'Add Note', level: 1 })).toBeVisible();
    const visual = page.getByRole('textbox', { name: 'Body' });
    await expect(visual).toBeVisible();
    expect(scripts.filter((path) => path.endsWith('/editor.js'))).toHaveLength(1);
    // The classic editor's two tabs and its toolbar, drawn with the editor's own styles: the page's policy
    // let them through.
    await expect(page.getByRole('tab', { name: 'Visual' })).toHaveAttribute('aria-selected', 'true');
    const toolbar = page.getByRole('toolbar', { name: 'Body formatting' });
    await expect(toolbar).toHaveCSS('display', 'flex');
    await expect(toolbar.getByRole('combobox', { name: 'Paragraph format' })).toHaveValue('p');

    await page.getByLabel('Title').fill(`First note ${run}`);
    await visual.click();
    await page.keyboard.type('A heading');
    await toolbar.getByRole('combobox', { name: 'Paragraph format' }).selectOption('Heading 2');
    await toolbar.getByRole('button', { name: 'Align center' }).click();
    await expect(toolbar.getByRole('button', { name: 'Align center' })).toHaveAttribute('aria-pressed', 'true');
    await page.keyboard.press('Enter');
    // The next paragraph starts as the last one ended, as in any editor. The same button takes it off again.
    await toolbar.getByRole('button', { name: 'Align center' }).click();
    await expect(toolbar.getByRole('button', { name: 'Align center' })).toHaveAttribute('aria-pressed', 'false');
    await page.keyboard.type('Plain and ');
    await toolbar.getByRole('button', { name: 'Bold' }).click();
    await expect(toolbar.getByRole('button', { name: 'Bold' })).toHaveAttribute('aria-pressed', 'true');
    await page.keyboard.type('bold');
    await toolbar.getByRole('button', { name: 'Bold' }).click();
    await page.keyboard.type(' text.');
    await page.keyboard.press('Enter');
    await toolbar.getByRole('button', { name: 'Bulleted list' }).click();
    await page.keyboard.type('one');
    await page.keyboard.press('Enter');
    await page.keyboard.type('two');

    // A link is given an address in the bar under the toolbar. Enter there is the link's, not the form's.
    await page.keyboard.press('Enter');
    await page.keyboard.press('Enter');
    await page.keyboard.type('a link');
    for (let letter = 0; letter < 'a link'.length; letter += 1) await page.keyboard.press('Shift+ArrowLeft');
    await toolbar.getByRole('button', { name: 'Insert or edit link' }).click();
    const address = page.getByRole('textbox', { name: 'Link address' });
    await address.fill('javascript:alert(1)');
    await address.press('Enter');
    await expect(address).toHaveAttribute('aria-invalid', 'true');
    await address.fill('https://example.com/page');
    await address.press('Enter');
    await expect(address).toBeHidden();
    await expect(page).toHaveURL('/admin/notes/new');
    // A link in the editor is text to edit: a click on it goes nowhere, in this tab or another.
    await visual.getByRole('link', { name: 'a link' }).click();
    await page.waitForTimeout(300);
    expect(page.context().pages()).toHaveLength(1);
    await expect(page).toHaveURL('/admin/notes/new');

    // The Text tab shows the HTML of what was written.
    await page.getByRole('tab', { name: 'Text' }).click();
    const source = page.locator('#field-body');
    await expect(source).toBeVisible();
    await expect(source).toHaveValue(
        '<h2 style="text-align: center;">A heading</h2><p>Plain and <strong>bold</strong> text.</p>' +
            '<ul><li><p>one</p></li><li><p>two</p></li></ul>' +
            '<p><a rel="noopener noreferrer" href="https://example.com/page">a link</a></p>',
    );
    // What is typed there is the text too, and whatever the editor can't hold doesn't come back from it.
    await source.fill('<p onclick="steal()">Typed as <em>HTML</em></p><script>steal()</script><img src=x onerror="steal()">');
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect(visual).toHaveText('Typed as HTML');
    await page.getByRole('tab', { name: 'Text' }).click();
    await expect(source).toHaveValue('<p>Typed as <em>HTML</em></p>');
    // Sent as typed in the Text tab, the server cleans it all the same.
    await source.fill('<h3>Kept</h3><p style="text-align:right;position:fixed">Right <a href="javascript:steal()">x</a></p><script>steal()</script>');

    // A date is picked in the browser's own date-and-time box.
    await expect(page.getByLabel('Publish on')).toHaveAttribute('type', 'datetime-local');
    await page.getByLabel('Publish on').fill('2026-12-24T09:30');
    await save(page, 'Add Note');
    await expect(page.getByRole('status')).toHaveText('Note added.');
    const row = page.locator('.wp-list-table tbody tr', { hasText: `First note ${run}` });
    await expect(row).toContainText('draft');
    await expect(row).toContainText('2026-12-24 09:30');

    // The form of the saved note shows it as it was stored: cleaned.
    await row.getByRole('link', { name: `Edit First note ${run}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.getByRole('textbox', { name: 'Body' })).toHaveText('KeptRight x');
    await expect(page.getByLabel('Publish on')).toHaveValue('2026-12-24T09:30');
    await page.getByRole('tab', { name: 'Text' }).click();
    // The editor's own reading of what the server stored: a link that leads nowhere is plain text to it.
    await expect(page.locator('#field-body')).toHaveValue('<h3>Kept</h3><p style="text-align: right;">Right x</p>');
});

test('the editor runs nothing of the text it is given, with or without the page\'s policy', async ({ page }) => {
    // The page's policy would stop a script in the text from running. The editor must not need it to: here the
    // policy is taken off the answers, and anything in the text that ran would say so.
    await page.route('**/admin/**', async (route) => {
        const response = await route.fetch();
        const headers = { ...response.headers() };
        delete headers['content-security-policy'];
        await route.fulfill({ response, headers });
    });
    await page.addInitScript(() => {
        const marked = window as unknown as { ran: number; steal(): void };
        marked.ran = 0;
        marked.steal = () => {
            marked.ran += 1;
        };
    });
    const ran = () => page.evaluate(() => (window as unknown as { ran: number }).ran);

    await signIn(page);
    // A note stored before the admin cleaned what it saves: handlers, a script, a frame, a script link.
    await page.goto('/admin/notes');
    await page.getByRole('link', { name: 'Edit From before' }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    const visual = page.getByRole('textbox', { name: 'Body' });
    await expect(visual).toContainText('Old text');
    await expect(visual.locator('img, script, iframe, [onclick]')).toHaveCount(0);
    // Clicking through the text, the link included, goes nowhere and runs nothing.
    await visual.getByText('a link').click();
    await expect(page).toHaveURL(/\/admin\/notes\/0\/edit$/);

    // The same typed into the Text tab and taken over by the Visual one.
    await page.getByRole('tab', { name: 'Text' }).click();
    await page
        .locator('#field-body')
        .fill('<p onclick="steal()">Typed <img src="x" onerror="steal()"><svg onload="steal()"></svg></p><script>steal()</script>');
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect(visual).toHaveText('Typed');
    await visual.getByText('Typed').click();
    // Time for anything that was going to load or run to have done so.
    await page.waitForTimeout(500);
    expect(await ran()).toBe(0);
    // The check above could have failed: with the policy off, a handler written into this page does run.
    await page.evaluate(() => {
        const button = document.createElement('button');
        button.setAttribute('onclick', 'steal()');
        document.body.append(button);
        button.click();
        button.remove();
    });
    expect(await ran()).toBe(1);
});

test('a list is narrowed by its drop-downs, and stays narrowed', async ({ page }) => {
    await signIn(page);
    const [out, writing] = [`Out now ${run}`, `Still writing ${run}`];
    for (const [title, status] of [
        [out, 'Published'],
        [writing, 'Draft'],
    ] as const) {
        await page.goto('/admin/notes/new');
        await page.getByLabel('Title').fill(title);
        await page.getByLabel('Status').selectOption(status);
        await save(page, 'Add Note');
        await expect(page.getByRole('status')).toHaveText('Note added.');
    }
    const titles = page.locator('.wp-list-table tbody .row-title');
    await expect(titles.filter({ hasText: out })).toHaveCount(1);
    await expect(titles.filter({ hasText: writing })).toHaveCount(1);

    const status = page.getByLabel('Filter by status');
    await expect(status).toHaveValue('');
    await status.selectOption('Published');
    await page.getByRole('button', { name: 'Filter', exact: true }).click();
    await expect(page).toHaveURL('/admin/notes?filter%5Bstatus%5D=published');
    await expect(titles.filter({ hasText: out })).toHaveCount(1);
    await expect(titles.filter({ hasText: writing })).toHaveCount(0);
    await expect(status).toHaveValue('published');

    // Opened afresh at that address, the list is as narrow and says so.
    await page.goto('/admin/notes?filter%5Bstatus%5D=draft');
    await expect(titles.filter({ hasText: writing })).toHaveCount(1);
    await expect(titles.filter({ hasText: out })).toHaveCount(0);
    await expect(status).toHaveValue('draft');
    // And wide again.
    await status.selectOption('');
    await page.getByRole('button', { name: 'Filter', exact: true }).click();
    await expect(page).toHaveURL('/admin/notes');
    await expect(titles.filter({ hasText: out })).toHaveCount(1);
});

test('a row that is not theirs has no way in, and the record says no', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/notes');
    const locked = page.locator('.wp-list-table tbody tr', { hasText: "Someone else's" });
    await expect(locked).toHaveCount(1);
    // Its title is text, and it has no Edit link; the row beside it has both.
    await expect(locked.getByRole('link')).toHaveCount(0);
    const open = page.locator('.wp-list-table tbody tr', { hasText: 'From before' });
    await expect(open.getByRole('link', { name: 'Edit From before' })).toHaveCount(1);
    // Asked for by its address, the record is refused, inside the admin's frame.
    const answer = await page.goto('/admin/notes/1/edit');
    expect(answer?.status()).toBe(403);
    await expect(page.locator('#field-title')).toHaveCount(0);
    await expect(page.getByText("Someone else's")).toHaveCount(0);
});

test('the editor arriving late goes on under the writer\'s hands', async ({ page }) => {
    // The editor's file is held back while someone starts writing in the plain box.
    let release: () => void = () => undefined;
    const held = new Promise<void>((resolve) => {
        release = resolve;
    });
    await page.route('**/vendor/admin/editor.js*', async (route) => {
        await held;
        await route.continue();
    });
    await signIn(page);
    await page.goto('/admin/notes/new');
    // The plain box, which the editor replaces. (The editor's own Text tab carries the same id.)
    const plain = page.locator('textarea#field-body.large-text');
    await expect(plain).toBeVisible();
    await plain.click();
    await page.keyboard.type('Started in the plain box');
    release();
    // The editor itself, not the plain box, which answers to the same name until it is gone.
    const visual = page.locator('.otw-editor-content [contenteditable]');
    await expect(visual).toBeVisible();
    await expect(plain).toHaveCount(0);
    await expect(visual).toBeFocused();
    // What was written is the editor's text, and the next keys land after it.
    await page.keyboard.type(', and went on.');
    await expect(visual).toHaveText('Started in the plain box, and went on.');
});
