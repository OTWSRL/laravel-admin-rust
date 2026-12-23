import { expect, test, type Locator, type Page } from '@playwright/test';
import { crc32, deflateSync } from 'node:zlib';
import { PASSWORD } from '../playwright.config';

/**
 * Pictures that come from another site, against the application itself. The example library serves a file named
 * `far-…` from the application under its other name, `http://localhost:8765`, which a browser takes for another
 * site, and names that folder as a picture source of its own pages. A browser takes a content security policy
 * with a document, so a document that was loaded on a page that names no such source refuses the pictures of a
 * page it then comes to from inside the admin. The page's own script then loads the page afresh, once, and only
 * when that loses nobody's work. What is asked here is that it does, in each engine (see playwright.config.ts for
 * running Firefox and WebKit).
 */

/** The other site, as e2e/serve.sh names it. A run against another copy of the application says where its is. */
const ELSEWHERE = process.env.E2E_ELSEWHERE ?? 'http://localhost:8765';

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Names no earlier run of these tests left behind, in any engine: the files are kept while the server runs. */
const run = `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;

/** A PNG of one colour, `width` by `height`. */
function png(width: number, height: number): Buffer {
    const chunk = (kind: string, data: Buffer) => {
        const body = Buffer.concat([Buffer.from(kind, 'latin1'), data]);
        const length = Buffer.alloc(4);
        length.writeUInt32BE(data.length);
        const sum = Buffer.alloc(4);
        sum.writeUInt32BE(crc32(body) >>> 0);
        return Buffer.concat([length, body, sum]);
    };
    const header = Buffer.alloc(13);
    header.writeUInt32BE(width, 0);
    header.writeUInt32BE(height, 4);
    header.set([8, 2, 0, 0, 0], 8);
    const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(width * 3, 0x66)]);
    const rows = Buffer.concat(Array.from({ length: height }, () => row));

    return Buffer.concat([
        Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
        chunk('IHDR', header),
        chunk('IDAT', deflateSync(rows)),
        chunk('IEND', Buffer.alloc(0)),
    ]);
}

/** Whether a picture was fetched and drawn. One the page's policy refused is complete and has no width. */
const drawn = (picture: Locator) => picture.evaluate((one: HTMLImageElement) => one.complete && one.naturalWidth > 0);
const refused = (picture: Locator) => picture.evaluate((one: HTMLImageElement) => one.complete && one.naturalWidth === 0);

/**
 * Adds a picture to the library on its upload screen, loaded as a document, and answers where it is served. The
 * screen is a page of the library's own, so its document names the source: the new file's picture is drawn there.
 */
async function add(page: Page, name: string): Promise<string> {
    await page.goto('/admin/files/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await page.locator('.admin-upload input[type=file]').setInputFiles([{ name, mimeType: 'image/png', buffer: png(320, 240) }]);
    const line = page.locator('.admin-uploads li', { hasText: name.replace(/\.png$/, '') });
    await expect(line.getByRole('link', { name: 'Edit' })).toBeVisible();
    const address = (await line.locator('img').getAttribute('src')) ?? '';

    return address.replace(/\?.*$/, '');
}

/** Every address the browser loads as the page's own document from here on: a visit inside the page is none. */
function documentsOf(page: Page): string[] {
    const loaded: string[] = [];
    page.on('request', (request) => {
        if (!request.isNavigationRequest() || request.frame() !== page.mainFrame()) return;
        const { pathname, search } = new URL(request.url());
        loaded.push(pathname + search);
    });

    return loaded;
}

/** The policy an address is answered with when it is loaded as a document. */
async function policyOf(page: Page, path: string): Promise<string> {
    const answer = await page.request.get(path);
    expect(answer.status()).toBe(200);

    return answer.headers()['content-security-policy'] ?? '';
}

const menu = (page: Page, name: string) => page.locator('#adminmenu').getByRole('link', { name, exact: true });
const tileOf = (page: Page, name: string) => page.locator(`.admin-grid img[alt="Alternative text of ${name}"]`);
/** The Visual tab's text: TinyMCE keeps it in a frame of its own. */
const visualOf = (page: Page) => page.frameLocator('iframe.tox-edit-area__iframe').locator('body');
const sourceOf = (page: Page) => page.locator('textarea.admin-editor-source');

/** Writes a note whose text is `html`, on its form loaded as a document, and answers the note's title. */
async function note(page: Page, title: string, html: string): Promise<string> {
    await page.goto('/admin/notes/new');
    await expect(page.getByRole('heading', { name: 'Add Note', level: 1 })).toBeVisible();
    await expect(visualOf(page)).toBeVisible();
    await page.getByLabel('Title').fill(title);
    await page.getByRole('tab', { name: 'Text' }).click();
    await sourceOf(page).fill(html);
    const answered = page.waitForResponse((response) => response.request().method() === 'POST');
    await page.getByRole('button', { name: 'Save Draft' }).click();
    await (await answered).request().redirectedTo()?.response();
    await expect(page.getByRole('status')).toHaveText('Note added.');

    return title;
}

test('a list come to from a page that names no source is loaded afresh once, and then shows its pictures', async ({ page }) => {
    await signIn(page);
    const name = `far-list-${run}.png`;
    const address = await add(page, name);
    expect(address).toMatch(new RegExp(`^${ELSEWHERE}/kept/\\d+$`));
    // The set-up this test counts on: the library's own pages name the folder, and the dashboard names nothing.
    expect(await policyOf(page, '/admin/files')).toContain(`img-src 'self' data: ${ELSEWHERE}/kept/;`);
    expect(await policyOf(page, '/admin')).toContain("img-src 'self' data:;");

    // The document is the dashboard's. A click in the menu is a visit inside it.
    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    const documents = documentsOf(page);
    await menu(page, 'Files').click();
    // The list is loaded afresh, by itself, and its picture is drawn.
    await expect.poll(() => documents).toEqual(['/admin/files']);
    await expect(tileOf(page, name)).toBeVisible();
    await expect.poll(() => drawn(tileOf(page, name))).toBe(true);
    // Once: nothing more is loaded while the page stands.
    await page.waitForTimeout(1500);
    expect(documents).toEqual(['/admin/files']);

    // From here the document is the library's own. Away and back inside it, the picture is drawn and nothing is
    // loaded afresh.
    await menu(page, 'Notes').click();
    await expect(page.getByRole('heading', { name: 'Notes', level: 1 })).toBeVisible();
    await menu(page, 'Files').click();
    await expect(tileOf(page, name)).toBeVisible();
    await expect.poll(() => drawn(tileOf(page, name))).toBe(true);
    await page.waitForTimeout(500);
    expect(documents).toEqual(['/admin/files']);
});

test('a picture from a site that is named nowhere loads the page afresh once and no more', async ({ page }) => {
    await signIn(page);
    const name = `stray-${run}.png`;
    const address = await add(page, name);
    // The library serves this one from a folder it does not name: not even its own page shows it.
    expect(address).toMatch(new RegExp(`^${ELSEWHERE}/stray/\\d+$`));
    expect(await policyOf(page, '/admin/files')).not.toContain('/stray');

    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    const documents = documentsOf(page);
    await menu(page, 'Files').click();
    await expect.poll(() => documents).toEqual(['/admin/files']);
    await expect(tileOf(page, name)).toBeVisible();
    await expect.poll(() => refused(tileOf(page, name))).toBe(true);
    // The page stands: it is not loaded again and again for a picture no document of it shows.
    await page.waitForTimeout(3000);
    expect(documents).toEqual(['/admin/files']);
    await expect(tileOf(page, name)).toBeVisible();

    // Nor when the page is come back to inside the document, which is now the library's own.
    await menu(page, 'Notes').click();
    await expect(page.getByRole('heading', { name: 'Notes', level: 1 })).toBeVisible();
    await menu(page, 'Files').click();
    await expect(tileOf(page, name)).toBeVisible();
    await expect.poll(() => refused(tileOf(page, name))).toBe(true);
    await page.waitForTimeout(1500);
    expect(documents).toEqual(['/admin/files']);
});

test('a text in the editor with such a picture is loaded afresh once and then shows it, and not while someone stands in a box', async ({ page }) => {
    await signIn(page);
    const address = await add(page, `far-text-${run}.png`);
    // Two pictures: one from the folder the library names, and one from a folder nobody names.
    const stray = address.replace('/kept/', '/stray/');
    const title = await note(
        page,
        `Seen from afar ${run}`,
        `<p>Seen from afar <img src="${address}" alt="far" width="320" height="240" /> <img src="${stray}" alt="stray" width="320" height="240" /></p>`,
    );

    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    const documents = documentsOf(page);
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    // The form is loaded afresh, by itself, once the editor has come and its pictures were refused.
    await expect.poll(() => documents, { timeout: 20_000 }).toHaveLength(1);
    expect(documents[0]).toMatch(/^\/admin\/notes\/\d+\/edit$/);
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.getByLabel('Title')).toHaveValue(title);
    const far = visualOf(page).locator('img[alt=far]');
    await expect(far).toHaveCount(1);
    await expect.poll(() => drawn(far)).toBe(true);
    // Once, for both pictures: the one that is named nowhere is refused still, and the form stands.
    await expect.poll(() => refused(visualOf(page).locator('img[alt=stray]'))).toBe(true);
    await page.waitForTimeout(3000);
    expect(documents).toHaveLength(1);

    // The same form, come to from the dashboard again, while the person stands in its title box before the
    // editor has come: the editor's file is held back, as on a slow line. The form stays as it is.
    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    documents.length = 0;
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    await page.route('**/vendor/admin/editor.js*', async (route) => {
        await held;
        await route.continue();
    });
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await page.getByLabel('Title').click();
    release();
    await expect(visualOf(page).locator('img[alt=far]')).toHaveCount(1);
    await expect.poll(() => refused(visualOf(page).locator('img[alt=far]'))).toBe(true);
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);
    await expect(page.getByLabel('Title')).toBeFocused();
});

test('nobody at work is interrupted: the chooser says what to do, and a page someone types in stays', async ({ page }) => {
    await signIn(page);
    const name = `far-kept-${run}.png`;
    const address = await add(page, name);
    // A text with code in it opens on the Text tab, so its picture is asked for only when the Visual tab is.
    const title = await note(
        page,
        `Opened as text ${run}`,
        `<p>Seen from afar <img src="${address}" alt="far" width="320" height="240" /></p>\n<!-- kept --><script>void 0</script>`,
    );

    // A new note, come to from the dashboard. Nothing is typed, and the library is opened.
    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    const documents = documentsOf(page);
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: 'Add Note' }).first().click();
    await expect(page.getByRole('heading', { name: 'Add Note', level: 1 })).toBeVisible();
    await expect(visualOf(page)).toBeVisible();
    await page.getByRole('button', { name: 'Add Media' }).click();
    const dialog = page.getByRole('dialog', { name: 'Add Media' });
    const tile = dialog.getByRole('button', { name: name.replace(/\.png$/, ''), exact: true });
    await expect(tile).toBeVisible();
    // The chooser's picture is refused, the page is not loaded afresh, and the chooser says what to do.
    await expect.poll(() => refused(tile.locator('img'))).toBe(true);
    await expect(dialog.getByRole('status')).toHaveText('Pictures show here once this page is loaded again. Save your changes first.');
    await page.waitForTimeout(1000);
    expect(documents).toEqual([]);
    // The file can be chosen all the same, and goes into the text, where it is refused too. The choice is the
    // person's work: the page is not loaded afresh for it either, and the text keeps the picture.
    await tile.click();
    await dialog.getByRole('button', { name: 'Insert into post' }).click();
    await expect(dialog).toHaveCount(0);
    await expect(visualOf(page).locator('img')).toHaveCount(1);
    await expect.poll(() => refused(visualOf(page).locator('img'))).toBe(true);
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);
    await expect(visualOf(page).locator('img')).toHaveAttribute('src', new RegExp(`^${address}`));

    // The note that opens on its Text tab, come to from inside the same document. Its title is changed, and
    // then its Visual tab is asked for: the picture is refused, and the page stays as the person has it.
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Text' })).toHaveAttribute('aria-selected', 'true');
    await page.getByLabel('Title').fill(`${title}, renamed`);
    await page.getByRole('heading', { name: 'Edit Note', level: 1 }).click();
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect(visualOf(page).locator('img')).toHaveCount(1);
    await expect.poll(() => refused(visualOf(page).locator('img'))).toBe(true);
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);
    await expect(page.getByLabel('Title')).toHaveValue(`${title}, renamed`);

    // The same with a tag put into the text by one of the Text tab's buttons, which is no typing.
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Text' })).toHaveAttribute('aria-selected', 'true');
    await page.getByRole('toolbar').getByRole('button', { name: 'b', exact: true }).click();
    await expect(sourceOf(page)).toHaveValue(/<strong><\/strong>/);
    await page.getByRole('heading', { name: 'Edit Note', level: 1 }).click();
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect(visualOf(page).locator('img')).toHaveCount(1);
    await expect.poll(() => refused(visualOf(page).locator('img'))).toBe(true);
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);
    await page.getByRole('tab', { name: 'Text' }).click();
    await expect(sourceOf(page)).toHaveValue(/<strong><\/strong>/);

    // The control: the same note with nothing typed. Its Visual tab loads the page afresh, once.
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Text' })).toHaveAttribute('aria-selected', 'true');
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect.poll(() => documents, { timeout: 20_000 }).toHaveLength(1);
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect.poll(() => drawn(visualOf(page).locator('img'))).toBe(true);
    await page.waitForTimeout(1000);
    expect(documents).toHaveLength(1);
});

test('a list is not loaded afresh while someone stands in one of its boxes, nor an upload screen for a file just sent', async ({ page }) => {
    await signIn(page);
    const name = `far-box-${run}.png`;
    await add(page, name);

    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    const documents = documentsOf(page);
    // The grid's own file is held back, as on a slow line, until the person stands in the search box.
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    await page.route('**/vendor/admin/media.js*', async (route) => {
        await held;
        await route.continue();
    });
    await menu(page, 'Files').click();
    await expect(page.getByRole('heading', { name: 'Files', level: 1 })).toBeVisible();
    const search = page.getByRole('searchbox');
    await search.fill('far');
    release();
    await expect(tileOf(page, name)).toBeVisible();
    await expect.poll(() => refused(tileOf(page, name))).toBe(true);
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);
    await expect(search).toHaveValue('far');
    await expect(search).toBeFocused();

    // On to the upload screen, still inside the dashboard's document. A file sent there is taken, its small
    // picture is refused, and the screen stays: the files behind it in the line would be lost with it.
    await page.getByRole('link', { name: 'Add File' }).first().click();
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    const sent = `far-sent-${run}.png`;
    await page.locator('.admin-upload input[type=file]').setInputFiles([{ name: sent, mimeType: 'image/png', buffer: png(320, 240) }]);
    const line = page.locator('.admin-uploads li', { hasText: sent.replace(/\.png$/, '') });
    await expect(line.getByRole('link', { name: 'Edit' })).toBeVisible();
    await expect.poll(() => refused(line.locator('img'))).toBe(true);
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);
    await expect(line.getByRole('link', { name: 'Edit' })).toBeVisible();

    // On to the record of the file just sent, by its line's link, still inside the dashboard's document. Nobody
    // stands in a box there: the screen is loaded afresh, once, and shows the file as the form has it.
    await line.getByRole('link', { name: 'Edit' }).click();
    await expect.poll(() => documents, { timeout: 20_000 }).toHaveLength(1);
    expect(documents[0]).toMatch(/^\/admin\/files\/\d+\/edit$/);
    const preview = page.locator('.admin-attachment img');
    await expect(preview).toBeVisible();
    await expect.poll(() => drawn(preview)).toBe(true);
    await page.waitForTimeout(1000);
    expect(documents).toHaveLength(1);
});

test('a file chosen for a form does not load the page afresh, and neither does a refusal of something that is no picture', async ({ page }) => {
    await signIn(page);
    const name = `far-cover-${run}.png`;
    await add(page, name);

    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    const documents = documentsOf(page);
    // A new record that holds a file, come to from the dashboard: its file is chosen from the library.
    await menu(page, 'Covers').click();
    await page.getByRole('link', { name: 'Add Cover' }).first().click();
    await expect(page.getByRole('heading', { name: 'Add Cover', level: 1 })).toBeVisible();
    const cover = page.getByRole('group', { name: 'File' });
    await cover.getByRole('button', { name: 'Select' }).click();
    const dialog = page.getByRole('dialog', { name: 'File' });
    await dialog.getByRole('button', { name: name.replace(/\.png$/, ''), exact: true }).click();
    await dialog.getByRole('button', { name: 'Select', exact: true }).click();
    await expect(dialog).toHaveCount(0);
    // The form shows the chosen file: refused in this document, and the form stays, with the choice made.
    await expect(cover.locator('img')).toBeVisible();
    await expect.poll(() => refused(cover.locator('img'))).toBe(true);
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);
    await expect(cover.getByRole('button', { name: 'Replace' })).toBeVisible();

    // A text that holds a frame and a film from the other site, and no picture. The page's policy refuses both,
    // in the editor's own document, when the Visual tab is asked for. Neither is a picture, and no fresh load
    // would show them: the form stays.
    const address = `${ELSEWHERE}/kept/0`;
    const title = await note(
        page,
        `Framed ${run}`,
        `<p>Framed and filmed</p>\n<iframe src="${address}"></iframe>\n<video src="${address}" preload="auto" autoplay muted></video>`,
    );
    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    documents.length = 0;
    const said: string[] = [];
    page.on('console', (message) => said.push(message.text()));
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Text' })).toHaveAttribute('aria-selected', 'true');
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect(page.locator('.admin-editor-note')).toBeVisible();
    await expect(visualOf(page)).toContainText('Framed and filmed');
    // The set-up this counts on: the browser did refuse something of the text that is no picture.
    await expect.poll(() => said.filter((line) => /frame-src|media-src|default-src/.test(line)).length).toBeGreaterThan(0);
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);

    // The same for the list. The document is a note's form here, which names the library's sources, so the
    // list come to inside it shows its pictures. Then something that is no picture is refused at the very
    // address of one of them: the test asks for it as a script would, which nothing of the admin's does.
    await page.goto('/admin/notes/new');
    await expect(page.getByRole('heading', { name: 'Add Note', level: 1 })).toBeVisible();
    documents.length = 0;
    await menu(page, 'Files').click();
    await expect(tileOf(page, name)).toBeVisible();
    await expect.poll(() => drawn(tileOf(page, name))).toBe(true);
    const kind = await page.evaluate(
        (shown) =>
            new Promise<string>((resolve) => {
                document.addEventListener('securitypolicyviolation', (event) => resolve(event.effectiveDirective), { once: true });
                void fetch(shown).catch(() => undefined);
            }),
        await tileOf(page, name).evaluate((one: HTMLImageElement) => one.src),
    );
    expect(kind).toBe('connect-src');
    await page.waitForTimeout(1500);
    expect(documents).toEqual([]);
    await expect.poll(() => drawn(tileOf(page, name))).toBe(true);
});
