import { expect, request, test, type Locator, type Page } from '@playwright/test';
import net from 'node:net';
import { crc32, deflateSync } from 'node:zlib';
import { PASSWORD } from '../playwright.config';

/**
 * Pictures that come from another site, against the application itself. The example library serves a file named
 * `far-…` from the application under its other name, `http://localhost:8765`, which a browser takes for another
 * site, and names that folder as a picture source of its own pages. A browser takes a content security policy
 * with a document, and a visit made inside the open page brings none. So the application answers a visit to a
 * page that names a source with a load of that page as a document, before anything of it is drawn, and the
 * document that follows names the source.
 *
 * A page that asks for itself again, by its own search, paging, view links and drop-downs or by the redirect
 * that follows a save, is in its own document already: the browser says where a visit comes from, and such a
 * visit is drawn inside the open page, as every visit once was.
 *
 * What is asked here, in each engine (see playwright.config.ts for running Firefox and WebKit): that it does;
 * that no page is ever drawn and then loaded again, so nothing typed, ticked or said in one is lost; that a
 * picture nobody named loads nothing; that what waits for a page waits for its document; and that nothing breaks
 * where a proxy takes the browser's word away.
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
 * Adds pictures to the library on its upload screen, loaded as a document, in the order given, and answers
 * where the last one is served.
 */
async function add(page: Page, ...names: string[]): Promise<string> {
    await page.goto('/admin/files/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await page.locator('.admin-upload input[type=file]').setInputFiles(names.map((name) => ({ name, mimeType: 'image/png', buffer: png(320, 240) })));
    await expect(page.locator('.admin-uploads li')).toHaveCount(names.length);
    await expect(page.locator('.admin-uploads progress')).toHaveCount(0);
    const line = page.locator('.admin-uploads li', { hasText: names.at(-1)!.replace(/\.png$/, '') });
    await expect(line.getByRole('link', { name: 'Edit' })).toBeVisible();
    const address = (await line.locator('img').getAttribute('src')) ?? '';

    return address.replace(/\?.*$/, '');
}

/**
 * Adds pictures to the library without showing them anywhere: sent as the upload screen sends them, by the test
 * itself, so that the browser has asked for none of them yet.
 */
async function send(page: Page, ...names: string[]) {
    const token = (await page.context().cookies()).find((one) => one.name === 'XSRF-TOKEN');
    for (const name of names) {
        const taken = await page.request.post('/admin/files/upload', {
            headers: { 'X-XSRF-TOKEN': decodeURIComponent(token?.value ?? ''), Accept: 'application/json' },
            multipart: { file: { name, mimeType: 'image/png', buffer: png(320, 240) } },
        });
        expect(taken.status()).toBe(201);
    }
}

/**
 * Every time the page asks for one of the admin's pages from here on, in order: `visit` when it is asked for
 * from inside the open page, `document` when the browser loads it, with the address and the status it was
 * answered with. A change (a save, a bulk action) is in it too, by its method.
 */
function comingsOf(page: Page): string[] {
    const comings: string[] = [];
    page.on('response', (response) => {
        const asked = response.request();
        const { pathname, search } = new URL(response.url());
        if (asked.frame() !== page.mainFrame() || !/^\/admin(\/|$)/.test(pathname) || /\/(pick|upload|dashboard\.boxes)$/.test(pathname)) return;
        // (A look of the test's own, `stands`, is none of the page's.)
        if (asked.method() === 'HEAD') return;
        // What the page's own script asks for is a visit: the chooser's rows, an upload and what stands in the boxes of the
        // Dashboard are left out above.
        const inside = ['xhr', 'fetch'].includes(asked.resourceType());
        const how = asked.method() !== 'GET' ? asked.method() : asked.isNavigationRequest() ? 'document' : inside ? 'visit' : null;
        if (how) comings.push(`${how} ${pathname}${search} ${response.status()}`);
    });

    return comings;
}

/** Only the documents among them. */
const documents = (comings: string[]) => comings.filter((coming) => coming.startsWith('document '));

/** Marks the document the page now is, so that a later look can tell whether it is still that one. */
const mark = (page: Page) => page.evaluate(() => void ((window as unknown as { stands?: boolean }).stands = true));

/**
 * Whether the page is still the document that was marked. It is asked once a request the page itself makes has
 * come back from the application: a load that something in the page had begun would have ended the page first.
 */
const stands = (page: Page) =>
    page
        .evaluate(async () => {
            await fetch('/admin/login', { method: 'HEAD', cache: 'no-store' }).catch(() => undefined);
            return (window as unknown as { stands?: boolean }).stands === true;
        })
        .catch(() => false);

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
    await page.getByRole('button', { name: 'Save Draft' }).click();
    await expect(page.getByRole('status')).toHaveText('Note added.');

    return title;
}

/** Stands on the dashboard, loaded as a document: what is clicked from here is a visit inside that document. */
async function onTheDashboard(page: Page) {
    await page.goto('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Holds a file of the admin's own back, as a slow line does, until the test lets it through. */
async function holdBack(page: Page, file: 'editor' | 'media'): Promise<() => void> {
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    await page.route(`**/vendor/admin/${file}.js*`, async (route) => {
        await held;
        await route.continue();
    });

    return release;
}

test('a list that names a picture source is loaded as a document when it is come to from inside the admin, and its own search, paging, views and filter are visits inside that document', async ({ page }) => {
    test.setTimeout(120_000);
    await signIn(page);
    // Five pictures of this test's own and a file that is no picture, so that its search has two pages of them.
    const names = [1, 2, 3, 4, 5].map((number) => `far-paged-${number}-${run}.png`);
    const address = await add(page, ...names);
    expect(address).toMatch(new RegExp(`^${ELSEWHERE}/kept/\\d+$`));
    const sheet = `paged-sheet-${run}`;
    await page.locator('.admin-upload input[type=file]').setInputFiles([
        { name: `${sheet}.pdf`, mimeType: 'application/pdf', buffer: Buffer.from('%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n') },
    ]);
    await expect(page.locator('.admin-uploads li')).toHaveCount(6);
    await expect(page.locator('.admin-uploads progress')).toHaveCount(0);
    // The set-up this test counts on: the library's own pages name the folder, and the dashboard names nothing.
    expect(await policyOf(page, '/admin/files')).toContain(`img-src 'self' data: ${ELSEWHERE}/kept/;`);
    expect(await policyOf(page, '/admin')).toContain("img-src 'self' data:;");

    await onTheDashboard(page);
    const comings = comingsOf(page);
    // A click in the menu is a visit inside the dashboard's document. It is answered with a load of the list as
    // a document: nothing of the list was drawn in a document that would refuse its pictures.
    await menu(page, 'Files').click();
    await expect(page.getByRole('heading', { name: 'Files', level: 1 })).toBeVisible();
    await expect(tileOf(page, names[4]!)).toBeVisible();
    await expect.poll(() => drawn(tileOf(page, names[4]!))).toBe(true);
    expect(comings).toEqual(['visit /admin/files 409', 'document /admin/files 200']);
    await expect(page).toHaveURL(/\/admin\/files$/);
    // And the document stands: it asks for nothing more by itself, so nothing is loaded again and again.
    await mark(page);
    expect(await stands(page)).toBe(true);
    expect(comings).toHaveLength(2);

    // Its search: the list asking for itself, drawn inside the document it has, whose policy names the source.
    comings.length = 0;
    await page.getByRole('searchbox').fill(`far-paged-`);
    await page.getByRole('button', { name: 'Search Files' }).click();
    await expect(page).toHaveURL(/\/admin\/files\?s=far-paged-$/);
    await expect(page.getByText('Search results for:')).toBeVisible();
    await expect(page.getByRole('searchbox')).toHaveValue('far-paged-');
    await expect.poll(() => drawn(tileOf(page, names[4]!))).toBe(true);
    expect(comings).toEqual(['visit /admin/files?s=far-paged- 200']);
    // Its paging: four tiles to a page, so the oldest two of the six are on the second.
    comings.length = 0;
    await page.getByRole('searchbox').fill(`paged-`);
    await page.getByRole('button', { name: 'Search Files' }).click();
    await expect(page).toHaveURL(/\?s=paged-$/);
    const searched = page.locator('.admin-grid .admin-tile');
    await expect(searched).toHaveCount(4);
    await page.getByRole('link', { name: 'Next page' }).first().click();
    await expect(page).toHaveURL(/\/admin\/files\?s=paged-&paged=2$/);
    await expect(searched.first()).toBeVisible();
    await expect.poll(async () => drawn(searched.first().locator('img'))).toBe(true);
    expect(comings).toEqual(['visit /admin/files?s=paged- 200', 'visit /admin/files?s=paged-&paged=2 200']);
    // Its other view, which starts at the first page.
    comings.length = 0;
    await page.getByRole('link', { name: 'List view' }).click();
    await expect(page).toHaveURL(/\/admin\/files\?mode=list&s=paged-$/);
    await expect(page.getByRole('link', { name: 'List view' })).toHaveAttribute('aria-current', 'page');
    const small = page.locator('.media-icon img').first();
    await expect(small).toBeVisible();
    await expect.poll(() => drawn(small)).toBe(true);
    const sheetsRow = page.getByRole('row', { name: new RegExp(sheet) });
    await expect(sheetsRow).toHaveCount(1);
    expect(comings).toEqual(['visit /admin/files?mode=list&s=paged- 200']);
    // Its drop-down.
    comings.length = 0;
    await page.getByLabel('Filter by kind').selectOption('picture');
    await page.getByRole('button', { name: 'Filter', exact: true }).click();
    await expect(page).toHaveURL(/filter%5Bkind%5D=picture/);
    await expect(page.getByLabel('Filter by kind')).toHaveValue('picture');
    await expect(sheetsRow).toHaveCount(0);
    await expect(page.locator('.media-icon img').first()).toBeVisible();
    await expect.poll(() => drawn(page.locator('.media-icon img').first())).toBe(true);
    expect(comings).toEqual(['visit /admin/files?mode=list&filter%5Bkind%5D=picture&s=paged- 200']);
    // All of it in the one document the list was loaded as.
    expect(await stands(page)).toBe(true);

    // The back button leads through the same addresses, and each list is what its address says.
    await page.goBack();
    await expect(page).toHaveURL(/\/admin\/files\?mode=list&s=paged-$/);
    await expect(page.getByRole('link', { name: 'List view' })).toHaveAttribute('aria-current', 'page');
    await expect(sheetsRow).toHaveCount(1);
    await page.goBack();
    await expect(page).toHaveURL(/\/admin\/files\?s=paged-&paged=2$/);
    await expect(searched.first()).toBeVisible();
    await expect.poll(async () => drawn(searched.first().locator('img'))).toBe(true);
    await page.goBack();
    await expect(page).toHaveURL(/\/admin\/files\?s=paged-$/);
    await expect(searched).toHaveCount(4);
    await page.goForward();
    await expect(page).toHaveURL(/\/admin\/files\?s=paged-&paged=2$/);
    await expect(searched.first()).toBeVisible();
    await expect.poll(async () => drawn(searched.first().locator('img'))).toBe(true);
    expect(await stands(page)).toBe(true);

    // Away to a page that names nothing, which is a visit as it always was, and back: a document again.
    comings.length = 0;
    await menu(page, 'Notes').click();
    await expect(page.getByRole('heading', { name: 'Notes', level: 1 })).toBeVisible();
    expect(comings).toEqual(['visit /admin/notes 200']);
    await menu(page, 'Files').click();
    await expect(page.getByRole('heading', { name: 'Files', level: 1 })).toBeVisible();
    await expect.poll(() => comings).toEqual(['visit /admin/notes 200', 'visit /admin/files 409', 'document /admin/files 200']);
});

test('a picture from a site that is named nowhere is refused, and nothing is loaded for it', async ({ page }) => {
    await signIn(page);
    const name = `stray-${run}.png`;
    const address = await add(page, name);
    // The library serves this one from a folder it does not name: not even its own page shows it.
    expect(address).toMatch(new RegExp(`^${ELSEWHERE}/stray/\\d+$`));
    expect(await policyOf(page, '/admin/files')).not.toContain('/stray');

    await onTheDashboard(page);
    const comings = comingsOf(page);
    await menu(page, 'Files').click();
    await expect(tileOf(page, name)).toBeVisible();
    await mark(page);
    await expect.poll(() => refused(tileOf(page, name))).toBe(true);
    // The page stands: it is the one document the visit was answered with, and no other follows it.
    expect(await stands(page)).toBe(true);
    expect(comings).toEqual(['visit /admin/files 409', 'document /admin/files 200']);
    await expect(tileOf(page, name)).toBeVisible();

    // Something else that the page's policy refuses, at the address of a picture the list does show: the test
    // asks for it as a script would, which nothing of the admin's does. Nothing is loaded for that either.
    const shown = `far-shown-${run}.png`;
    await add(page, shown);
    await page.goto('/admin/files');
    await expect(tileOf(page, shown)).toBeVisible();
    await expect.poll(() => drawn(tileOf(page, shown))).toBe(true);
    await mark(page);
    comings.length = 0;
    const kind = await page.evaluate(
        (shown) =>
            new Promise<string>((resolve) => {
                document.addEventListener('securitypolicyviolation', (event) => resolve(event.effectiveDirective), { once: true });
                void fetch(shown).catch(() => undefined);
            }),
        await tileOf(page, shown).evaluate((one: HTMLImageElement) => one.src),
    );
    expect(kind).toBe('connect-src');
    expect(await stands(page)).toBe(true);
    expect(comings).toEqual([]);
});

test('a text with a picture nobody named loads nothing afresh, however often it is come to', async ({ page }) => {
    test.setTimeout(120_000);
    await signIn(page);
    const stray = `${ELSEWHERE}/stray/0`;
    const titles = [];
    for (const number of [1, 2]) {
        titles.push(await note(page, `Strayed ${number} ${run}`, `<p>Strayed <img src="${stray}" alt="stray" width="320" height="240" /></p>`));
    }

    await onTheDashboard(page);
    const comings = comingsOf(page);
    // To the first, to the second, and back to the first, each time from the list.
    for (const title of [titles[0]!, titles[1]!, titles[0]!]) {
        comings.length = 0;
        await menu(page, 'Notes').click();
        await page.getByRole('link', { name: `Edit ${title}` }).click();
        await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
        await expect(page.getByLabel('Title')).toHaveValue(title);
        await mark(page);
        const picture = visualOf(page).locator('img[alt=stray]');
        await expect(picture).toHaveCount(1);
        await expect.poll(() => refused(picture)).toBe(true);
        // The form's own document was loaded once, when it was come to, because the form names the library's
        // source. The picture that no policy names is refused in it, and nothing is loaded for that.
        expect(await stands(page)).toBe(true);
        expect(comings).toHaveLength(3);
        expect(comings[0]).toBe('visit /admin/notes 200');
        expect(comings[1]).toMatch(/^visit \/admin\/notes\/\d+\/edit 409$/);
        expect(comings[2]).toMatch(/^document \/admin\/notes\/\d+\/edit 200$/);
    }
});

test('what is typed in a form while the editor\'s file is on its way stays, whatever pictures its text holds', async ({ page }) => {
    test.setTimeout(120_000);
    await signIn(page);
    const address = await add(page, `far-text-${run}.png`);
    // Two pictures: one from the folder the library names, and one from a folder nobody names.
    const stray = address.replace('/kept/', '/stray/');
    const title = await note(
        page,
        `Seen from afar ${run}`,
        `<p>Seen from afar <img src="${address}" alt="far" width="320" height="240" /> <img src="${stray}" alt="stray" width="320" height="240" /></p>`,
    );

    await onTheDashboard(page);
    const comings = comingsOf(page);
    // The editor's file is held back, as on a slow line, while the person changes the title and the status and
    // then leaves the boxes.
    const release = await holdBack(page, 'editor');
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.getByLabel('Title')).toHaveValue(title);
    await mark(page);
    await page.getByLabel('Title').fill('TYPED WHILE THE EDITOR WAS ON ITS WAY');
    await page.locator('#submitdiv').getByLabel('Status').selectOption('published');
    await page.getByRole('heading', { name: 'Edit Note', level: 1 }).click();
    await expect(page.getByLabel('Title')).not.toBeFocused();
    release();
    // The editor comes. The library's picture is drawn, since the form's own document names its source, and the
    // other one is refused. Neither loads anything, and what was typed is as it was typed.
    const far = visualOf(page).locator('img[alt=far]');
    await expect(far).toHaveCount(1);
    await expect.poll(() => drawn(far)).toBe(true);
    await expect.poll(() => refused(visualOf(page).locator('img[alt=stray]'))).toBe(true);
    expect(await stands(page)).toBe(true);
    await expect(page.getByLabel('Title')).toHaveValue('TYPED WHILE THE EDITOR WAS ON ITS WAY');
    await expect(page.locator('#submitdiv').getByLabel('Status')).toHaveValue('published');
    expect(documents(comings)).toHaveLength(1);
    expect(comings.filter((coming) => /\/edit /.test(coming)).map((coming) => coming.replace(/\d+/, 'N'))).toEqual([
        'visit /admin/notes/N/edit 409',
        'document /admin/notes/N/edit 200',
    ]);
});

test('a paragraph typed into the plain box of a text before the editor came is there when the Visual tab is opened', async ({ page }) => {
    test.setTimeout(120_000);
    await signIn(page);
    const address = await add(page, `far-plain-${run}.png`);
    const title = await note(page, `Written plainly ${run}`, `<p>Seen from afar <img src="${address}" alt="far" width="320" height="240" /></p>`);

    await onTheDashboard(page);
    const comings = comingsOf(page);
    const release = await holdBack(page, 'editor');
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    // Until the editor's file has come, the text stands in a plain box. The person writes in it.
    const plain = page.locator('textarea#field-body');
    await expect(plain).toBeVisible();
    await mark(page);
    await plain.click();
    await plain.press('End');
    await page.keyboard.type('A PARAGRAPH TYPED IN THE PLAIN BOX.');
    release();
    // The editor takes the box's place under their hands, on its Text tab, with what they wrote. They open the
    // Visual tab: the paragraph is there, the picture is drawn, and nothing was loaded.
    await expect(page.getByRole('tab', { name: 'Visual' })).toBeVisible();
    await expect(sourceOf(page)).toHaveValue(/A PARAGRAPH TYPED IN THE PLAIN BOX\./);
    await page.getByRole('tab', { name: 'Visual' }).click();
    await expect(visualOf(page)).toContainText('A PARAGRAPH TYPED IN THE PLAIN BOX.');
    const far = visualOf(page).locator('img[alt=far]');
    await expect(far).toHaveCount(1);
    await expect.poll(() => drawn(far)).toBe(true);
    expect(await stands(page)).toBe(true);
    await expect(visualOf(page)).toContainText('A PARAGRAPH TYPED IN THE PLAIN BOX.');
    expect(documents(comings)).toHaveLength(1);
});

test('a name typed into a form that shows a file of the library stays, and the file\'s picture is drawn', async ({ page }) => {
    test.setTimeout(120_000);
    await signIn(page);
    const name = `far-cover-${run}.png`;
    await add(page, name);
    // A record that holds that file, made on its form loaded as a document.
    await page.goto('/admin/covers/new');
    await expect(page.getByRole('heading', { name: 'Add Cover', level: 1 })).toBeVisible();
    await page.getByLabel('Name').fill(`Cover ${run}`);
    const cover = page.getByRole('group', { name: 'File' });
    await cover.getByRole('button', { name: 'Select' }).click();
    const dialog = page.getByRole('dialog', { name: 'File' });
    const tile = dialog.getByRole('button', { name: name.replace(/\.png$/, ''), exact: true });
    // The chooser's own pictures are drawn: the form's document names the library's source.
    await expect(tile).toBeVisible();
    await expect.poll(() => drawn(tile.locator('img'))).toBe(true);
    await tile.click();
    await dialog.getByRole('button', { name: 'Select', exact: true }).click();
    await expect(dialog).toHaveCount(0);
    // And so is the file just chosen.
    await expect(cover.locator('img')).toBeVisible();
    await expect.poll(() => drawn(cover.locator('img'))).toBe(true);
    await page.getByRole('button', { name: 'Add Cover' }).click();
    await expect(page.getByRole('status')).toHaveText('Cover added.');

    // The record's form, come to from the dashboard, while the file of the attachment field is on its way: the
    // person types a name and leaves the box.
    await onTheDashboard(page);
    const comings = comingsOf(page);
    const release = await holdBack(page, 'media');
    await menu(page, 'Covers').click();
    await page.getByRole('link', { name: `Edit Cover ${run}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Cover', level: 1 })).toBeVisible();
    await mark(page);
    await page.getByLabel('Name').fill('TYPED WHILE THE FIELD WAS ON ITS WAY');
    await page.getByRole('heading', { name: 'Edit Cover', level: 1 }).click();
    await expect(page.getByLabel('Name')).not.toBeFocused();
    release();
    const shown = page.getByRole('group', { name: 'File' }).locator('img');
    await expect(shown).toBeVisible();
    await expect.poll(() => drawn(shown)).toBe(true);
    expect(await stands(page)).toBe(true);
    await expect(page.getByLabel('Name')).toHaveValue('TYPED WHILE THE FIELD WAS ON ITS WAY');
    expect(comings.map((coming) => coming.replace(/\d+\/edit/, 'N/edit'))).toEqual([
        'visit /admin/covers 200',
        'visit /admin/covers/N/edit 409',
        'document /admin/covers/N/edit 200',
    ]);
});

test('tiles ticked in a grid stay ticked when tiles further down are asked for', async ({ page }) => {
    test.setTimeout(120_000);
    // The tiles from the third on are put far down the page, so that every engine asks for their pictures only
    // when they are scrolled to, as it does in a long grid.
    await page.addInitScript(() => {
        document.addEventListener('DOMContentLoaded', () => {
            const far = document.createElement('style');
            far.textContent = '.admin-grid .admin-tile:nth-child(n+3){margin-top:6000px}';
            document.head.append(far);
        });
    });
    await signIn(page);
    // Newest first: the two that the site serves itself come first in the grid, the two from the named source last.
    const far = [`far-ticked-1-${run}.png`, `far-ticked-2-${run}.png`];
    const near = [`near-ticked-1-${run}.png`, `near-ticked-2-${run}.png`];
    await send(page, ...far, ...near);

    await onTheDashboard(page);
    const comings = comingsOf(page);
    // A link inside the admin to the grid as it is searched: a visit, like any click in the open page.
    await page.evaluate((href) => {
        const link = document.createElement('a');
        link.href = href;
        link.textContent = 'The ticked ones';
        document.querySelector('#wpbody-content')?.prepend(link);
    }, `/admin/files?s=ticked-`);
    await page.getByRole('link', { name: 'The ticked ones' }).click();
    await expect(page.getByRole('heading', { name: 'Files', level: 1 })).toBeVisible();
    await expect(page.locator('.admin-grid .admin-tile')).toHaveCount(4);
    await mark(page);
    // In Firefox the far tiles' pictures have not been asked for yet. (Chromium and WebKit, as these tests
    // start them, ask for every tile's picture at once, however far down it is.)
    if (test.info().project.name === 'firefox') {
        expect(await tileOf(page, far[0]!).evaluate((one: HTMLImageElement) => one.complete && one.naturalWidth > 0)).toBe(false);
    }
    for (const name of near) await page.getByLabel(`Select ${name.replace(/\.png$/, '')}`).check();
    await page.getByRole('heading', { name: 'Files', level: 1 }).click();
    // Scrolled to, they are asked for, and drawn: the document is the list's own.
    for (const name of far) {
        await tileOf(page, name).scrollIntoViewIfNeeded();
        await expect.poll(() => drawn(tileOf(page, name))).toBe(true);
    }
    expect(await stands(page)).toBe(true);
    for (const name of near) await expect(page.getByLabel(`Select ${name.replace(/\.png$/, '')}`)).toBeChecked();
    expect(comings).toEqual(['visit /admin/files?s=ticked- 409', 'document /admin/files?s=ticked- 200']);
});

/** A second session of the administrator's, for a change made beside the page: its cookies and its token. */
async function elsewhereSignedIn(baseURL: string) {
    const api = await request.newContext({ baseURL });
    await api.get('/admin/login');
    const tokenOf = async () => decodeURIComponent((await api.storageState()).cookies.find((one) => one.name === 'XSRF-TOKEN')?.value ?? '');
    const entered = await api.post('/admin/login', {
        data: { email: 'admin@example.test', password: PASSWORD },
        headers: { 'X-XSRF-TOKEN': await tokenOf() },
        maxRedirects: 0,
    });
    expect([302, 303]).toContain(entered.status());

    return { api, tokenOf };
}

test('the word of a save, and of a save that was refused, is on the page that follows it: the form itself, or the document of another page', async ({ page, baseURL }) => {
    test.setTimeout(120_000);
    await signIn(page);
    const title = await note(page, `Kept in step ${run}`, '<p>No picture yet.</p>');

    await onTheDashboard(page);
    const comings = comingsOf(page);
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(visualOf(page)).toContainText('No picture yet.');
    const form = new URL(page.url()).pathname;

    // Someone else saves the note meanwhile, and puts a picture from a site nobody names into its text.
    const other = await elsewhereSignedIn(baseURL!);
    try {
        const saved = await other.api.put(form, {
            data: {
                values: {
                    title: `${title}, changed elsewhere`,
                    body: `<p>Changed elsewhere <img src="${ELSEWHERE}/stray/0" alt="stray" width="320" height="240" /></p>`,
                    status: 'draft',
                    at: '',
                },
            },
            headers: { 'X-XSRF-TOKEN': await other.tokenOf(), 'X-Requested-With': 'XMLHttpRequest', Accept: 'application/json' },
            maxRedirects: 0,
        });
        expect([302, 303]).toContain(saved.status());
    } finally {
        await other.api.dispose();
    }
    // The person changes the title and saves. The save is refused, and its word is on the page that follows, beside what was
    // typed: there when the other person's text has been drawn and its picture refused, and there afterwards.
    await page.getByLabel('Title').fill('The person\'s own change');
    comings.length = 0;
    await page.getByRole('button', { name: 'Save Draft' }).click();
    const refusal = page.getByRole('alert').filter({ hasText: "Somebody else saved this note after you opened it, so yours isn't saved yet." });
    await expect(refusal).toBeVisible();
    await mark(page);
    await expect(page.getByLabel('Title')).toHaveValue("The person's own change");
    const picture = visualOf(page).locator('img[alt=stray]');
    await expect(picture).toHaveCount(1);
    await expect.poll(() => refused(picture)).toBe(true);
    expect(await stands(page)).toBe(true);
    await expect(refusal).toBeVisible();
    // The redirect led back to the form, which asked for itself: a visit, in the form's own document.
    expect(comings).toEqual([`PUT ${form} 303`, `visit ${form} 200`]);

    // A save that is taken: its word is there the same way, with what was saved. The other one's title gives way to it.
    await page.getByLabel('Title').fill(`${title}, saved`);
    comings.length = 0;
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Save Draft' }).click();
    await expect(page.getByRole('status')).toHaveText('Note updated.');
    await expect(page.getByLabel('Title')).toHaveValue(`${title}, saved`);
    expect(comings).toEqual([`PUT ${form} 303`, `visit ${form} 200`]);
    expect(await stands(page)).toBe(true);

    // Where what was done leads to another page that names a source, that page is loaded as a document, and
    // the word waits for it: a file deleted on its own screen, and the library's list after it.
    const gone = `far-gone-${run}.png`;
    await add(page, gone);
    await page.locator('.admin-uploads').getByRole('link', { name: 'Edit' }).click();
    await expect(page.getByRole('heading', { name: 'Edit File', level: 1 })).toBeVisible();
    comings.length = 0;
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Delete permanently' }).click();
    await expect(page.getByRole('heading', { name: 'Files', level: 1 })).toBeVisible();
    await expect(page.getByText('File permanently deleted.')).toBeVisible();
    await mark(page);
    expect(await stands(page)).toBe(true);
    await expect(page.getByText('File permanently deleted.')).toBeVisible();
    expect(comings.map((coming) => coming.replace(/ 30[23]$/, ' 30x'))).toEqual(['POST /admin/files/bulk 30x', 'visit /admin/files 409', 'document /admin/files 200']);
});

/**
 * A proxy in front of the application that takes the browser's word of where a request comes from away, as a
 * front that is told to send no `Referer` does. Each connection carries one request.
 */
async function withoutReferer(baseURL: string): Promise<{ origin: string; close(): Promise<void> }> {
    const application = new URL(baseURL);
    const open = new Set<net.Socket>();
    const server = net.createServer((client) => {
        open.add(client);
        client.on('close', () => open.delete(client));
        client.on('error', () => undefined);
        let head = Buffer.alloc(0);
        const decide = (data: Buffer) => {
            head = Buffer.concat([head, data]);
            const end = head.indexOf('\r\n\r\n');
            if (end < 0) return;
            client.off('data', decide);
            const kept = head
                .subarray(0, end)
                .toString('latin1')
                .split('\r\n')
                .filter((line) => !/^(referer|connection):/i.test(line));
            const copy = net.connect(Number(application.port), application.hostname);
            copy.on('error', () => client.destroy());
            copy.write(`${kept.join('\r\n')}\r\nConnection: close\r\n\r\n`);
            copy.write(head.subarray(end + 4));
            client.pipe(copy);
            copy.pipe(client);
        };
        client.on('data', decide);
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));

    return {
        origin: `http://127.0.0.1:${(server.address() as net.AddressInfo).port}`,
        close: () => {
            for (const client of open) client.destroy();
            return new Promise<void>((resolve) => server.close(() => resolve()));
        },
    };
}

test('where a proxy takes the browser\'s word away, every coming is a document, and a save refused for what was typed still keeps it', async ({ page, baseURL }) => {
    test.setTimeout(120_000);
    await signIn(page);
    const name = `far-wordless-${run}.png`;
    await add(page, name);
    const title = await note(page, `Wordless ${run}`, '<p>As it was saved.</p>');
    const proxy = await withoutReferer(baseURL!);
    try {
        // The session is the one signed in above: a cookie is the host's, whatever the port.
        await page.goto(`${proxy.origin}/admin`);
        await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
        const comings = comingsOf(page);
        await menu(page, 'Files').click();
        await expect(tileOf(page, name)).toBeVisible();
        await expect.poll(() => drawn(tileOf(page, name))).toBe(true);
        // The list's own search: nothing says that the list asks for itself, so it is a document too. It works.
        await page.getByRole('searchbox').fill('far-wordless-');
        await page.getByRole('button', { name: 'Search Files' }).click();
        await expect(page).toHaveURL(/\/admin\/files\?s=far-wordless-$/);
        await expect.poll(() => drawn(tileOf(page, name))).toBe(true);
        expect(comings).toEqual([
            'visit /admin/files 409',
            'document /admin/files 200',
            'visit /admin/files?s=far-wordless- 409',
            'document /admin/files?s=far-wordless- 200',
        ]);

        // A note's form. A paragraph is written and the title emptied, which the form refuses: the form is
        // drawn again where it stands, with what was written and what was wrong. What says so here is the
        // refusal itself, waiting in the session.
        await menu(page, 'Notes').click();
        await page.getByRole('link', { name: `Edit ${title}` }).click();
        await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
        await expect(visualOf(page)).toContainText('As it was saved.');
        await mark(page);
        await visualOf(page).locator('p').first().click();
        await page.keyboard.press('End');
        await page.keyboard.type(' AND A SENTENCE WRITTEN SINCE.');
        await page.getByLabel('Title').fill('');
        comings.length = 0;
        await page.getByRole('button', { name: 'Save Draft' }).click();
        await expect(page.getByText('Title is required.')).toBeVisible();
        expect(await stands(page)).toBe(true);
        await expect(visualOf(page)).toContainText('As it was saved. AND A SENTENCE WRITTEN SINCE.');
        expect(comings.map((coming) => coming.replace(/\d+\/edit/, 'N/edit'))).toEqual(['PUT /admin/notes/N/edit 303', 'visit /admin/notes/N/edit 200']);
        // With the title put back the save is taken, and its word is on the document that follows.
        await page.getByLabel('Title').fill(`${title}, finished`);
        comings.length = 0;
        await page.getByRole('button', { name: 'Save Draft' }).click();
        await expect(page.getByRole('status')).toHaveText('Note updated.');
        await expect(visualOf(page)).toContainText('As it was saved. AND A SENTENCE WRITTEN SINCE.');
        expect(comings.map((coming) => coming.replace(/\d+\/edit/, 'N/edit'))).toEqual([
            'PUT /admin/notes/N/edit 303',
            'visit /admin/notes/N/edit 409',
            'document /admin/notes/N/edit 200',
        ]);
    } finally {
        await proxy.close();
    }
});

test('a save refused for what was typed is drawn again where it stands, with everything that was typed', async ({ page }) => {
    test.setTimeout(120_000);
    await signIn(page);
    const title = await note(page, `Half written ${run}`, '<p>As it was saved.</p>');
    await onTheDashboard(page);
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: `Edit ${title}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(visualOf(page)).toContainText('As it was saved.');
    await mark(page);
    const comings = comingsOf(page);

    // A paragraph is written, and the title is emptied, which the form refuses.
    await visualOf(page).locator('p').first().click();
    await page.keyboard.press('End');
    await page.keyboard.type(' AND A SENTENCE WRITTEN SINCE.');
    await page.getByLabel('Title').fill('');
    await page.getByRole('button', { name: 'Save Draft' }).click();
    await expect(page.getByText('Title is required.')).toBeVisible();
    // The form is the one the person was writing in: the same document, with what they wrote.
    expect(await stands(page)).toBe(true);
    await expect(visualOf(page)).toContainText('As it was saved. AND A SENTENCE WRITTEN SINCE.');
    expect(comings.map((coming) => coming.replace(/\d+\/edit/, 'N/edit'))).toEqual(['PUT /admin/notes/N/edit 303', 'visit /admin/notes/N/edit 200']);
    // With the title put back, the save is taken, with what was written.
    await page.getByLabel('Title').fill(`${title}, finished`);
    await page.getByRole('button', { name: 'Save Draft' }).click();
    await expect(page.getByRole('status')).toHaveText('Note updated.');
    await expect(visualOf(page)).toContainText('As it was saved. AND A SENTENCE WRITTEN SINCE.');
});

test('what comes into a page while someone works in it is shown: the chooser\'s files, a picture put into a text, a file just sent', async ({ page }) => {
    test.setTimeout(120_000);
    await signIn(page);
    const name = `far-kept-${run}.png`;
    const address = await add(page, name);

    // A new note, come to from the dashboard. The library is opened: its pictures are drawn, since the form's
    // document names the library's source, and so is the one put into the text.
    await onTheDashboard(page);
    const comings = comingsOf(page);
    await menu(page, 'Notes').click();
    await page.getByRole('link', { name: 'Add Note' }).first().click();
    await expect(page.getByRole('heading', { name: 'Add Note', level: 1 })).toBeVisible();
    await expect(visualOf(page)).toBeVisible();
    await mark(page);
    await page.getByRole('button', { name: 'Add Media' }).click();
    const dialog = page.getByRole('dialog', { name: 'Add Media' });
    const tile = dialog.getByRole('button', { name: name.replace(/\.png$/, ''), exact: true });
    await expect(tile).toBeVisible();
    await expect.poll(() => drawn(tile.locator('img'))).toBe(true);
    await expect(dialog.getByRole('status')).toHaveText('');
    await tile.click();
    await dialog.getByRole('button', { name: 'Insert into post' }).click();
    await expect(dialog).toHaveCount(0);
    await expect(visualOf(page).locator('img')).toHaveCount(1);
    await expect.poll(() => drawn(visualOf(page).locator('img'))).toBe(true);
    await expect(visualOf(page).locator('img')).toHaveAttribute('src', new RegExp(`^${address}`));
    expect(await stands(page)).toBe(true);
    expect(comings).toEqual(['visit /admin/notes 200', 'visit /admin/notes/new 409', 'document /admin/notes/new 200']);

    // The upload screen, come to from the list. A file sent there is taken, and its small picture is drawn.
    await onTheDashboard(page);
    comings.length = 0;
    await menu(page, 'Files').click();
    await page.getByRole('link', { name: 'Add File' }).first().click();
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await mark(page);
    const sent = `far-sent-${run}.png`;
    await page.locator('.admin-upload input[type=file]').setInputFiles([{ name: sent, mimeType: 'image/png', buffer: png(320, 240) }]);
    const line = page.locator('.admin-uploads li', { hasText: sent.replace(/\.png$/, '') });
    await expect(line.getByRole('link', { name: 'Edit' })).toBeVisible();
    await expect.poll(() => drawn(line.locator('img'))).toBe(true);
    expect(await stands(page)).toBe(true);
    // On to the record of the file just sent, by its line's link: its own document, which shows the file.
    await line.getByRole('link', { name: 'Edit' }).click();
    const preview = page.locator('.admin-attachment img');
    await expect(preview).toBeVisible();
    await expect.poll(() => drawn(preview)).toBe(true);
    expect(comings.map((coming) => coming.replace(/\d+\/edit/, 'N/edit'))).toEqual([
        'visit /admin/files 409',
        'document /admin/files 200',
        'visit /admin/files/new 409',
        'document /admin/files/new 200',
        'visit /admin/files/N/edit 409',
        'document /admin/files/N/edit 200',
    ]);
});
