import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page, email = 'admin@example.test') {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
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

/** The Visual tab's text: TinyMCE keeps it in a frame of its own. */
const visualOf = (page: Page) => page.frameLocator('iframe.tox-edit-area__iframe').locator('body');
/** The Text tab's box. */
const sourceOf = (page: Page) => page.locator('textarea.admin-editor-source');

/** Counts whatever of a text runs: the text's own code calls `top.steal()`. */
async function watch(page: Page) {
    await page.addInitScript(() => {
        if (window.top !== window) return;
        const marked = window as unknown as { ran: number; steal(): void };
        marked.ran = 0;
        marked.steal = () => {
            marked.ran += 1;
        };
    });

    return () => page.evaluate(() => (window as unknown as { ran: number }).ran);
}

const CODE = '<h3>Kept</h3>\n<p onclick="top.steal()" class="lead">Mine</p>\n<script>top.steal()</script>\n<!-- a note -->';

test('formatted text is written in an editor like the classic one, and only its form fetches the editor', async ({ page }) => {
    const scripts: string[] = [];
    page.on('request', (request) => {
        if (request.resourceType() === 'script') scripts.push(new URL(request.url()).pathname);
    });
    const problems: string[] = [];
    page.on('console', (message) => {
        // The browser says the page's policy stopped a handler when the editor only reads a text that has one,
        // without ever putting it where it could run. The next test takes the policy away and shows none runs.
        if (message.text().startsWith('Executing inline event handler violates')) return;
        // A visit to a form that names a picture source is answered with a load of the form as a document: the
        // framework's own answer for that, a 409 that names the address, which a browser's console notes as it
        // notes every answer of that kind.
        if (message.text().includes('status of 409 (Conflict)')) return;
        if (['error', 'warning'].includes(message.type())) problems.push(message.text());
    });
    page.on('response', (response) => {
        if (response.status() === 409 && response.headers()['x-inertia-location']) return;
        if (response.status() >= 400) problems.push(`${response.status()} ${response.url()}`);
    });
    const ran = await watch(page);
    await signIn(page);
    // Nothing so far has fetched the editor: not the sign-in, not the dashboard, not a list, not another form.
    await page.goto('/admin/notes');
    await expect(page.getByRole('heading', { name: 'Notes', level: 1 })).toBeVisible();
    await page.goto('/admin/users/new');
    await expect(page.getByRole('heading', { name: 'Add User', level: 1 })).toBeVisible();
    expect(scripts.filter((path) => path.endsWith('/editor.js'))).toEqual([]);

    await page.goto('/admin/notes/new');
    await expect(page.getByRole('heading', { name: 'Add Note', level: 1 })).toBeVisible();
    const visual = visualOf(page);
    await expect(visual).toBeVisible();
    // One file, with the editor, its skin and its icons inside: nothing else is fetched for it, and the
    // page's policy let all of it through.
    expect(scripts.filter((path) => path.endsWith('/editor.js'))).toHaveLength(1);
    expect(scripts.filter((path) => /tinymce|theme|skin|plugin/.test(path))).toEqual([]);
    await expect(page.getByRole('tab', { name: 'Visual' })).toHaveAttribute('aria-selected', 'true');
    await expect(page.locator('.tox-toolbar__group').first()).toBeVisible();
    // An Administrator's HTML is saved as written, so nothing says it will be filtered.
    await expect(page.locator('.admin-editor-filtered')).toHaveCount(0);

    await page.getByLabel('Title').fill(`First note ${run}`);
    await visual.click();
    await page.keyboard.type('A heading');
    await page.locator('button[data-mce-name="blocks"]').click();
    await page.locator('.tox-collection__item', { hasText: 'Heading 2' }).click();
    await page.getByRole('button', { name: 'Align center' }).click();
    await page.keyboard.press('Enter');
    await page.keyboard.type('Plain and ');
    await page.getByRole('button', { name: 'Bold' }).click();
    await page.keyboard.type('bold');
    await page.getByRole('button', { name: 'Bold' }).click();
    await page.keyboard.type(' text.');
    await page.keyboard.press('Enter');
    await page.keyboard.type('a link');
    for (let letter = 0; letter < 'a link'.length; letter += 1) await page.keyboard.press('Shift+ArrowLeft');
    await page.getByRole('button', { name: 'Insert/edit link' }).click();
    await page.getByRole('dialog').getByLabel('URL').fill('https://example.com/page?a=1&b=2');
    await page.getByRole('dialog').getByRole('button', { name: 'Save' }).click();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await expect(page).toHaveURL('/admin/notes/new');

    // The Text tab shows the HTML of what was written.
    await page.getByRole('tab', { name: 'Text' }).click();
    const source = sourceOf(page);
    await expect(source).toBeVisible();
    await expect(source).toHaveValue(
        '<h2 style="text-align: center;">A heading</h2>\n<p>Plain and <strong>bold</strong> text.</p>\n' +
            '<p><a href="https://example.com/page?a=1&amp;b=2">a link</a></p>',
    );
    // What is typed there is the text: an Administrator's own code included.
    await source.fill(CODE);
    // A date is picked in the browser's own date-and-time box.
    await expect(page.getByLabel('Publish on')).toHaveAttribute('type', 'datetime-local');
    await page.getByLabel('Publish on').fill('2026-12-24T09:30');
    await save(page, 'Save Draft');
    await expect(page.getByRole('status')).toHaveText('Note added.');
    const row = page.locator('.wp-list-table tbody tr', { hasText: `First note ${run}` });
    await expect(row).toContainText('draft');
    await expect(row).toContainText('2026-12-24 09:30');

    // The form of the saved note opens on the Text tab, because its text has code in it, and shows it as
    // it was written, to the character.
    await row.getByRole('link', { name: `Edit First note ${run}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Text' })).toHaveAttribute('aria-selected', 'true');
    await expect(sourceOf(page)).toHaveValue(CODE);
    await expect(page.getByLabel('Publish on')).toHaveValue('2026-12-24T09:30');
    // Looked at in the Visual tab, which says what it doesn't keep, and back: nothing was typed, so nothing
    // has changed, and a save of the title alone leaves the text as it was.
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect(page.locator('.admin-editor-note')).toBeVisible();
    await expect(visualOf(page)).toContainText('Mine');
    await visualOf(page).getByText('Mine').click();
    await page.getByRole('tab', { name: 'Text' }).click();
    await expect(sourceOf(page)).toHaveValue(CODE);
    await page.getByRole('tab', { name: 'Visual' }).click();
    await page.getByLabel('Title').fill(`First note ${run}, renamed`);
    await save(page, 'Save Draft');
    await expect(page.getByRole('status')).toHaveText('Note updated.');
    await expect(sourceOf(page)).toHaveValue(CODE);

    // Changed in the Visual tab, it is the Visual tab's text: the code it doesn't keep is gone, as it said.
    await page.getByRole('tab', { name: 'Visual' }).click();
    await visualOf(page).getByText('Mine').click();
    await page.keyboard.press('End');
    await page.keyboard.type(' too');
    await page.getByRole('tab', { name: 'Text' }).click();
    await expect(sourceOf(page)).toHaveValue('<h3>Kept</h3>\n<p class="lead">Mine too</p>\n<!-- a note -->');

    // Nothing of the text ran in the admin, and the editor had nothing to complain of.
    expect(await ran()).toBe(0);
    expect(problems).toEqual([]);
});

test('a screen with a title is laid out as WordPress lays out a post', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/notes/new');
    await expect(visualOf(page)).toBeVisible();
    // The title large at the top, with WordPress's own prompt; the editor under it; Publish at the side, with
    // the fields that were put there and the button that saves.
    const title = page.locator('#titlediv input');
    await expect(title).toHaveAttribute('placeholder', 'Add title');
    await expect(page.getByLabel('Title')).toHaveId('field-title');
    const publish = page.locator('#postbox-container-1 #submitdiv');
    await expect(publish.getByRole('heading', { name: 'Publish' })).toBeVisible();
    await expect(publish.getByLabel('Status')).toHaveValue('draft');
    await expect(publish.getByLabel('Publish on')).toHaveAttribute('type', 'datetime-local');
    // WordPress's two buttons for something not yet published.
    await expect(publish.getByRole('button', { name: 'Save Draft' })).toBeVisible();
    await expect(publish.getByRole('button', { name: 'Publish', exact: true })).toBeVisible();
    // A date that lies ahead is when it will be published.
    await publish.getByLabel('Publish on').fill('2099-01-01T09:00');
    await expect(publish.getByRole('button', { name: 'Schedule' })).toBeVisible();
    await publish.getByLabel('Publish on').fill('');
    await expect(publish.getByRole('button', { name: 'Publish', exact: true })).toBeVisible();
    const column = await page.locator('#post-body-content').boundingBox();
    const side = await publish.boundingBox();
    expect(side!.x).toBeGreaterThan(column!.x + column!.width);
    // A screen without a title field is still a table of rows.
    await page.goto('/admin/users/new');
    await expect(page.locator('.form-table')).toBeVisible();
    await expect(page.locator('#poststuff')).toHaveCount(0);

    // The toolbar is WordPress's: one row, and a second behind its last button, which the browser remembers.
    await page.goto('/admin/notes/new');
    await expect(visualOf(page)).toBeVisible();
    const strike = page.getByRole('button', { name: 'Strikethrough' });
    await expect(page.getByRole('button', { name: 'Bold' })).toBeVisible();
    await expect(strike).toBeHidden();
    await page.locator('button[data-mce-name="wpadv"]').click();
    await expect(strike).toBeVisible();
    await page.reload();
    await expect(visualOf(page)).toBeVisible();
    await expect(page.getByRole('button', { name: 'Strikethrough' })).toBeVisible();
    await page.locator('button[data-mce-name="wpadv"]').click();
    await expect(page.getByRole('button', { name: 'Strikethrough' })).toBeHidden();
    // The line at the bottom counts the words.
    await visualOf(page).click();
    await page.keyboard.type('Three words here');
    await expect(page.locator('.tox-statusbar__wordcount')).toHaveText('3 words');

    // The Text tab has WordPress's buttons: each puts its tag round what is selected.
    await page.getByRole('tab', { name: 'Text' }).click();
    const source = sourceOf(page);
    await expect(source).toHaveValue('<p>Three words here</p>');
    await source.focus();
    await source.evaluate((box: HTMLTextAreaElement) => box.setSelectionRange(3, 8));
    await page.getByRole('toolbar', { name: 'Body tags' }).getByRole('button', { name: 'b', exact: true }).click();
    await expect(source).toHaveValue('<p><strong>Three</strong> words here</p>');
    // And it is the text that is saved.
    await page.getByLabel('Title').fill(`Laid out ${run}`);
    await save(page, 'Save Draft');
    await expect(page.getByRole('status')).toHaveText('Note added.');
    const row = page.locator('.wp-list-table tbody tr', { hasText: `Laid out ${run}` });
    await expect(row).toContainText('draft');
    await row.getByRole('link', { name: `Edit Laid out ${run}` }).click();
    await page.getByRole('tab', { name: 'Text' }).click();
    await expect(sourceOf(page)).toHaveValue('<p><strong>Three</strong> words here</p>');
    // Publish publishes, whatever the Status box still says, and what is published has one button: Update.
    await expect(page.locator('#submitdiv').getByLabel('Status')).toHaveValue('draft');
    await save(page, 'Publish');
    await expect(page.getByRole('status')).toHaveText('Note updated.');
    await expect(page.locator('#submitdiv').getByLabel('Status')).toHaveValue('published');
    await expect(page.locator('#submitdiv').getByRole('button', { name: 'Update' })).toBeVisible();
    await expect(page.locator('#submitdiv').getByRole('button', { name: 'Save Draft' })).toHaveCount(0);
    // Update saves the form as it stands: set back to Draft, it is a draft again.
    await page.locator('#submitdiv').getByLabel('Status').selectOption('draft');
    await save(page, 'Update');
    await expect(page.locator('#submitdiv').getByLabel('Status')).toHaveValue('draft');
    await expect(page.locator('#submitdiv').getByRole('button', { name: 'Save Draft' })).toBeVisible();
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
    const ran = await watch(page);

    await signIn(page);
    // A note whose text holds handlers, a script, a frame and a script link, as stored.
    await page.goto('/admin/notes');
    await page.getByRole('link', { name: 'Edit From before' }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(sourceOf(page)).toHaveValue(/Old text/);
    await page.getByRole('tab', { name: 'Visual' }).click();
    const visual = visualOf(page);
    await expect(visual).toContainText('Old text');
    // What it keeps of a frame is the frame alone, shut: no content of its own, and no scripts allowed in it.
    await expect(visual.locator('script, [onclick], [onerror], [href^="javascript"], iframe[srcdoc], iframe:not([sandbox=""])')).toHaveCount(0);
    // Clicking through the text, the link included, goes nowhere and runs nothing.
    await visual.getByText('Old text').click();
    await visual.getByText('a link').click();
    await expect(page).toHaveURL(/\/admin\/notes\/0\/edit$/);

    // The same typed into the Text tab and taken over by the Visual one.
    await page.getByRole('tab', { name: 'Text' }).click();
    await sourceOf(page).fill(
        '<p onclick="top.steal()">Typed <img src="x" onerror="top.steal()"><svg onload="top.steal()"></svg></p>' +
            '<script>top.steal()</script><a href="javascript:top.steal()">go</a><iframe srcdoc="<script>top.steal()</script>"></iframe>',
    );
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect(visual).toContainText('Typed');
    await visual.getByText('Typed').click();
    await visual.getByText('go').click();
    // Time for anything that was going to load or run to have done so.
    await page.waitForTimeout(500);
    expect(await ran()).toBe(0);
    // The check above could have failed: with the policy off, a handler written into this page does run,
    // and so would one inside the editor's own frame.
    await page.evaluate(() => {
        const button = document.createElement('button');
        button.setAttribute('onclick', 'steal()');
        document.body.append(button);
        button.click();
        button.remove();
    });
    expect(await ran()).toBe(1);
    await visual.evaluate((body) => {
        const button = body.ownerDocument.createElement('button');
        button.setAttribute('onclick', 'top.steal()');
        body.append(button);
        button.click();
        button.remove();
    });
    expect(await ran()).toBe(2);
});

test('someone whose HTML is filtered is told so, and what they save is filtered', async ({ page, browser }) => {
    const menu = page.locator('#adminmenu');
    // Ada makes a role that opens Notes and holds no right to unfiltered HTML, and gives it to Eli.
    await signIn(page);
    await menu.getByRole('link', { name: 'Roles' }).click();
    await page.getByRole('link', { name: 'Add Role' }).click();
    await page.getByLabel('Name').fill('note-writers');
    for (const capability of ['Enter the admin', 'See accounts']) await page.getByLabel(capability, { exact: true }).check();
    await expect(page.getByLabel('Save any HTML, scripts included', { exact: true })).not.toBeChecked();
    await page.getByRole('button', { name: 'Add Role' }).click();
    await expect(page.getByRole('status')).toHaveText('Role added.');
    await menu.getByRole('link', { name: 'Users' }).click();
    await page.getByRole('link', { name: 'Edit Eli Evans' }).click();
    let saved = page.waitForResponse((response) => response.request().method() === 'PUT');
    await page.locator('#field-role').selectOption('note-writers');
    await page.getByRole('button', { name: 'Update User' }).click();
    await saved;

    const theirs = await browser.newContext();
    const eli = await theirs.newPage();
    const ran = await watch(eli);
    await signIn(eli, 'eli@example.test');
    await eli.goto('/admin/notes/new');
    await expect(visualOf(eli)).toBeVisible();
    await expect(eli.locator('.admin-editor-filtered')).toHaveText(
        'Scripts, styles, embeds and anything else your role may not save are removed when you save.',
    );
    await eli.getByLabel('Title').fill(`Filtered note ${run}`);
    await eli.getByRole('tab', { name: 'Text' }).click();
    await sourceOf(eli).fill(
        '<p onclick="top.steal()" style="text-align: right; position: fixed">Mine <b>bold</b> ' +
            '<a href="javascript:top.steal()">x</a> <a href="https://example.com/">y</a></p><script>top.steal()</script>',
    );
    await save(eli, 'Save Draft');
    await expect(eli.getByRole('status')).toHaveText('Note added.');
    await eli.getByRole('link', { name: `Edit Filtered note ${run}` }).click();
    await expect(eli.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await eli.getByRole('tab', { name: 'Text' }).click();
    await expect(sourceOf(eli)).toHaveValue(
        '<p style="text-align: right;">Mine <b>bold</b> <a rel="noopener noreferrer">x</a> ' +
            '<a href="https://example.com/" rel="noopener noreferrer">y</a></p>top.steal()',
    );
    expect(await ran()).toBe(0);
    await theirs.close();

    // Left as it was found: Eli with no role, and the role gone.
    saved = page.waitForResponse((response) => response.request().method() === 'PUT');
    await page.locator('#field-role').selectOption('_none');
    await page.getByRole('button', { name: 'Update User' }).click();
    await saved;
    await menu.getByRole('link', { name: 'Roles' }).click();
    await page.getByRole('checkbox', { name: 'Select note-writers' }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Apply' }).first().click();
    await expect(page.getByRole('status')).toContainText('deleted');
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
        await save(page, status === 'Published' ? 'Publish' : 'Save Draft');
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
    // Half a tag, as someone writing HTML by hand has at any moment, and the cursor in the middle of it.
    await page.keyboard.type('Hello <stro');
    for (let letter = 0; letter < '<stro'.length; letter += 1) await page.keyboard.press('ArrowLeft');
    release();
    // The editor comes on its Text tab, with what was written as it was written and the cursor where it was.
    const source = sourceOf(page);
    await expect(source).toBeVisible();
    await expect(plain).toHaveCount(0);
    await expect(page.getByRole('tab', { name: 'Text' })).toHaveAttribute('aria-selected', 'true');
    await expect(source).toBeFocused();
    await expect(source).toHaveValue('Hello <stro');
    await page.keyboard.type('there ');
    await expect(source).toHaveValue('Hello there <stro');
});
