import { expect, test, type Page } from '@playwright/test';
import { crc32, deflateSync } from 'node:zlib';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page, email = 'admin@example.test') {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Names no earlier run of these tests left behind: the files are kept while the server runs. */
const run = Date.now().toString(36);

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

const PDF = Buffer.from('%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n');

/** Uploads files on the upload screen, and waits until each has its answer. */
async function upload(page: Page, files: { name: string; buffer: Buffer }[]) {
    await page.goto('/admin/files/new');
    await expect(page.getByRole('heading', { name: 'Upload New Files', level: 1 })).toBeVisible();
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await page.locator('.admin-upload input[type=file]').setInputFiles(
        files.map((file) => ({ name: file.name, mimeType: 'application/octet-stream', buffer: file.buffer })),
    );
    await expect(page.locator('.admin-uploads li')).toHaveCount(files.length);
    await expect(page.locator('.admin-uploads progress')).toHaveCount(0);
}

/** The scripts a page fetches, by path. */
function scriptsOf(page: Page): string[] {
    const scripts: string[] = [];
    page.on('request', (request) => {
        if (request.resourceType() === 'script') scripts.push(new URL(request.url()).pathname);
    });

    return scripts;
}

/** What the browser says is wrong: an error, or something the page's policy stopped. */
function problemsOf(page: Page): string[] {
    const problems: string[] = [];
    page.on('console', (message) => {
        // A visit to a page that names a picture source is answered with a load of the page as a document: the
        // framework's own answer for that, a 409 that names the address, which a browser's console notes as it
        // notes every answer of that kind.
        if (message.text().includes('status of 409 (Conflict)')) return;
        if (['error', 'warning'].includes(message.type())) problems.push(message.text());
    });
    page.on('pageerror', (error) => problems.push(String(error)));

    return problems;
}

/** The Visual tab's text: TinyMCE keeps it in a frame of its own. */
const visualOf = (page: Page) => page.frameLocator('iframe.tox-edit-area__iframe').locator('body');
/** The Text tab's box. */
const sourceOf = (page: Page) => page.locator('textarea.admin-editor-source');

test('files are added on the upload screen, each with its own answer, and only such screens fetch their file', async ({ page }) => {
    const scripts = scriptsOf(page);
    const problems = problemsOf(page);
    await signIn(page);
    // Nothing so far has fetched the building blocks' own file: not the dashboard, not a plain list, not a form.
    await page.goto('/admin/notes');
    await expect(page.getByRole('heading', { name: 'Notes', level: 1 })).toBeVisible();
    await page.goto('/admin/users/new');
    await expect(page.getByRole('heading', { name: 'Add User', level: 1 })).toBeVisible();
    expect(scripts.filter((path) => path.endsWith('/media.js'))).toEqual([]);

    await page.goto('/admin/files/new');
    await expect(page.getByRole('heading', { name: 'Upload New Files', level: 1 })).toBeVisible();
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Select Files' })).toBeVisible();
    await expect(page.getByText('Maximum upload file size: 195 KB.')).toBeVisible();
    expect(scripts.filter((path) => path.endsWith('/media.js'))).toHaveLength(1);
    // The file chooser offers what the screen takes.
    await expect(page.locator('.admin-upload input[type=file]')).toHaveAttribute('accept', '.png,.pdf');

    // Four files at once: two that are taken, one the screen refuses, and one too large to send at all.
    const sent: string[] = [];
    page.on('request', (request) => {
        if (request.method() === 'POST' && request.url().endsWith('/admin/files/upload')) sent.push(request.url());
    });
    await page.locator('.admin-upload input[type=file]').setInputFiles([
        { name: `view-${run}.png`, mimeType: 'image/png', buffer: png(320, 240) },
        { name: `paper-${run}.pdf`, mimeType: 'application/pdf', buffer: PDF },
        { name: `tool-${run}.png`, mimeType: 'image/png', buffer: Buffer.from('MZ not a picture') },
        { name: `huge-${run}.png`, mimeType: 'image/png', buffer: Buffer.alloc(200_001, 1) },
    ]);
    const lines = page.locator('.admin-uploads li');
    await expect(lines).toHaveCount(4);
    await expect(page.locator('.admin-uploads progress')).toHaveCount(0);
    await expect(lines.nth(0)).toContainText(`view-${run}`);
    await expect(lines.nth(0).getByRole('link', { name: 'Edit' })).toBeVisible();
    await expect(lines.nth(0).locator('img')).toBeVisible();
    await expect(lines.nth(1).getByRole('link', { name: 'Edit' })).toBeVisible();
    await expect(lines.nth(2)).toContainText('Sorry, you are not allowed to upload this file type.');
    await expect(lines.nth(3)).toContainText(`huge-${run}.png exceeds the maximum upload size for this site.`);
    // The one too large was said at once, with nothing of it sent.
    expect(sent).toHaveLength(3);

    // A file dropped on the box is taken like one that was chosen.
    await page.evaluate(
        ({ name, bytes }) => {
            const carried = new DataTransfer();
            carried.items.add(new File([new Uint8Array(bytes)], name, { type: 'application/pdf' }));
            document.querySelector('.admin-drop')?.dispatchEvent(new DragEvent('drop', { dataTransfer: carried, bubbles: true, cancelable: true }));
        },
        { name: `dropped-${run}.pdf`, bytes: [...PDF] },
    );
    await expect(lines).toHaveCount(5);
    await expect(lines.nth(4).getByRole('link', { name: 'Edit' })).toBeVisible();

    // What a refused file is told is drawn as text.
    expect(problems.filter((problem) => !problem.includes('422') && !problem.includes('413'))).toEqual([]);
});

test('a list with a grid is shown as tiles and as a table, and a file is deleted from either', async ({ page }) => {
    const problems = problemsOf(page);
    await signIn(page);
    await upload(page, [
        { name: `one-${run}.png`, buffer: png(200, 150) },
        { name: `two-${run}.pdf`, buffer: PDF },
        { name: `three-${run}.png`, buffer: png(60, 60) },
    ]);

    await page.goto(`/admin/files?s=${run}`);
    await expect(page.getByRole('heading', { name: 'Files', level: 1 })).toBeVisible();
    // The grid: a picture's tile is its picture, any other file's a sheet of paper with its name.
    const tiles = page.locator('.admin-grid .admin-tile');
    await expect(tiles.first()).toBeVisible();
    await expect(page.getByRole('link', { name: `Edit three-${run}` }).locator('img')).toBeVisible();
    await expect(page.getByRole('link', { name: `Edit two-${run}` })).toContainText(`two-${run}.pdf`);
    const drawn = await page
        .getByRole('link', { name: `Edit three-${run}` })
        .locator('img')
        .evaluate((picture: HTMLImageElement) => picture.complete && picture.naturalWidth > 0);
    expect(drawn).toBe(true);
    await expect(page.getByRole('link', { name: 'Grid view' })).toHaveAttribute('aria-current', 'page');

    // Ticked in the grid, a file is deleted by the list's own bulk controls.
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByLabel(`Select three-${run}`).check();
    await page.getByLabel('Select bulk action').selectOption('delete');
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByText('File permanently deleted.')).toBeVisible();
    await expect(page.getByRole('link', { name: `Edit three-${run}` })).toHaveCount(0);

    // The table: the same rows, a picture small beside its title, and the action under each row.
    await page.getByRole('link', { name: 'List view' }).click();
    await expect(page).toHaveURL(/mode=list/);
    await expect(page.getByRole('link', { name: 'List view' })).toHaveAttribute('aria-current', 'page');
    const row = page.getByRole('row', { name: new RegExp(`one-${run}`) });
    await expect(row.locator('.media-icon img')).toBeVisible();
    page.once('dialog', (dialog) => void dialog.accept());
    await row.hover();
    await row.getByRole('button', { name: 'Delete permanently' }).click();
    await expect(page.getByText('File permanently deleted.')).toBeVisible();
    await expect(page.getByRole('row', { name: new RegExp(`one-${run}`) })).toHaveCount(0);
    // The search and the view are where they were.
    await expect(page).toHaveURL(/mode=list/);
    await expect(page.getByRole('row', { name: new RegExp(`two-${run}`) })).toBeVisible();

    expect(problems).toEqual([]);
});

test('only what this person may change can be ticked, in the grid and in the table', async ({ page }) => {
    await signIn(page);
    // A file of the person's own, one of somebody else's, one that is deleted and not opened, and one that is never deleted.
    const [mine, theirs, binned, stays] = [`mine-tick-${run}`, `locked--tick-${run}`, `unopened--tick-${run}`, `never-deleted--tick-${run}`];
    await upload(page, [mine, theirs, binned, stays].map((name) => ({ name: `${name}.png`, buffer: png(60, 60) })));
    const box = (name: string) => page.getByLabel(`Select ${name}`);
    const edit = (name: string) => page.getByRole('link', { name: `Edit ${name}` });

    for (const mode of ['grid', 'list']) {
        await page.goto(`/admin/files?s=tick-${run}${mode === 'list' ? '&mode=list' : ''}`);
        for (const [name, ticked, opened] of [[mine, 1, 1], [binned, 1, 0], [stays, 0, 1], [theirs, 0, 0]] as const) {
            await expect(page.getByText(mode === 'grid' ? name : `${name}.png`).or(page.getByTitle(name)).first()).toBeVisible();
            await expect(box(mode === 'grid' ? name : `${name}.png`), `${name} in the ${mode}`).toHaveCount(ticked);
            await expect(edit(mode === 'grid' ? name : `${name}.png`), `${name} in the ${mode}`).toHaveCount(opened);
        }
    }

    // Under a row, as its box: the file that isn't opened can be deleted, and the other two have nothing.
    const row = (name: string) => page.getByRole('row').filter({ hasText: `${name}.png` });
    await expect(row(binned).getByRole('button', { name: 'Delete permanently' })).toHaveCount(1);
    await expect(row(stays).getByRole('button', { name: 'Delete permanently' })).toHaveCount(0);
    await expect(row(theirs).getByRole('button', { name: 'Delete permanently' })).toHaveCount(0);

    // "Select all" ticks what has a box, and what it ticked is done.
    await page.getByRole('checkbox', { name: 'Select all' }).check();
    await expect(page.locator('tbody input[type=checkbox]:checked')).toHaveCount(2);
    await page.getByLabel('Select bulk action').selectOption('delete');
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByText('2 files permanently deleted.')).toBeVisible();
    await expect(row(theirs)).toBeVisible();
    await expect(row(stays)).toBeVisible();
    await expect(row(mine)).toHaveCount(0);

    // What a browser sends for them all the same is refused as before.
    const id = await row(stays).getByRole('link', { name: 'Edit' }).first().getAttribute('href');
    const proof = (await page.context().cookies()).find((cookie) => cookie.name === 'XSRF-TOKEN');
    const sent = await page.request.post('/admin/files/bulk', {
        headers: { 'X-XSRF-TOKEN': decodeURIComponent(proof?.value ?? ''), Origin: 'http://127.0.0.1:8765' },
        form: { action: 'delete', 'ids[]': /files\/(\d+)\/edit/.exec(id ?? '')?.[1] ?? '' },
    });
    expect(sent.status()).toBe(403);
});

test('a selection that is refused leaves the list as it stands, and says so', async ({ page }) => {
    await signIn(page);
    const [mine, stays] = [`mine-refused-${run}`, `never-deleted--refused-${run}`];
    await upload(page, [mine, stays].map((name) => ({ name: `${name}.png`, buffer: png(60, 60) })));
    await page.goto(`/admin/files?mode=list&s=refused-${run}`);
    const row = (name: string) => page.getByRole('row').filter({ hasText: `${name}.png` });
    const id = /files\/(\d+)\/edit/.exec((await row(stays).getByRole('link', { name: 'Edit' }).first().getAttribute('href')) ?? '')?.[1];
    // The page is an old one: what it sends isn't this person's to delete any more.
    await page.route('**/admin/files/bulk*', (route) => {
        const sent = route.request().postDataJSON() as { ids: string[] };
        return route.continue({ postData: JSON.stringify({ ...sent, ids: [...sent.ids, id] }) });
    });
    await row(mine).getByRole('checkbox').check();
    await page.getByLabel('Select bulk action').selectOption('delete');
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('alert')).toContainText('Sorry, you are not allowed to do this with all of the files you ticked.');
    await expect(page).toHaveURL(/mode=list/);
    await expect(row(mine).getByRole('checkbox')).toBeChecked();
    await expect(page.getByLabel('Select bulk action')).toHaveValue('delete');
    await expect(row(stays)).toHaveCount(1);
});

test('a file\'s own screen shows the file and offers what may be done to it', async ({ page }) => {
    await signIn(page);
    await upload(page, [{ name: `own-${run}.png`, buffer: png(200, 150) }]);
    await page.locator('.admin-uploads').getByRole('link', { name: 'Edit' }).click();

    await expect(page.getByRole('heading', { name: 'Edit File', level: 1 })).toBeVisible();
    const preview = page.locator('.admin-attachment img');
    await expect(preview).toBeVisible();
    await expect(preview).toHaveAttribute('alt', `Alternative text of own-${run}.png`);
    // A preview and nothing else: no way to choose another file.
    await expect(page.locator('.admin-attachment button')).toHaveCount(0);

    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Delete permanently' }).click();
    await expect(page.getByRole('heading', { name: 'Files', level: 1 })).toBeVisible();
    await expect(page.getByText('File permanently deleted.')).toBeVisible();
});

test('Add Media puts a file of the library into a text, as it is chosen and placed', async ({ page }) => {
    const scripts = scriptsOf(page);
    const problems = problemsOf(page);
    await signIn(page);
    await upload(page, [
        { name: `chosen-${run}.png`, buffer: png(640, 480) },
        { name: `linked-${run}.pdf`, buffer: PDF },
    ]);

    await page.goto('/admin/notes/new');
    await expect(page.getByRole('heading', { name: 'Add Note', level: 1 })).toBeVisible();
    const visual = visualOf(page);
    await expect(visual).toBeVisible();
    const before = scripts.filter((path) => path.endsWith('/media.js')).length;
    const add = page.getByRole('button', { name: 'Add Media' });
    await expect(add).toBeVisible();
    // It stands above the editor at its left, as WordPress has it, in one row with the two tabs at the right.
    const [button, sign, tab, box] = await Promise.all(
        [add, add.locator('svg'), page.getByRole('tab', { name: 'Visual' }), page.locator('.admin-editor-box')].map(
            async (one) => (await one.boundingBox())!,
        ),
    );
    expect(Math.abs(button!.x - box!.x)).toBeLessThanOrEqual(1);
    expect(Math.round(box!.y - button!.y - button!.height)).toBe(4);
    expect(tab!.y).toBeGreaterThanOrEqual(button!.y);
    expect(Math.abs(sign!.y + sign!.height / 2 - button!.y - button!.height / 2)).toBeLessThanOrEqual(1);
    await page.getByLabel('Title').fill(`With a picture ${run}`);
    await visual.click();
    await page.keyboard.type('Before. ');

    // The library opens in a dialog, and is fetched for it only now.
    await add.click();
    const dialog = page.getByRole('dialog', { name: 'Add Media' });
    await expect(dialog).toBeVisible();
    expect(scripts.filter((path) => path.endsWith('/media.js')).length).toBe(before + 1);
    await expect(dialog.getByRole('tab', { name: 'Media Library' })).toHaveAttribute('aria-selected', 'true');
    const insert = dialog.getByRole('button', { name: 'Insert into post' });
    await expect(insert).toBeDisabled();
    // Escape closes it, with nothing put into the text, and the button has the keyboard again.
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(add).toBeFocused();

    await add.click();
    await dialog.getByLabel('Search media').fill(`chosen-${run}`);
    const tile = dialog.getByRole('button', { name: `chosen-${run}`, exact: true });
    await expect(tile).toBeVisible();
    await tile.click();
    await expect(tile).toHaveAttribute('aria-pressed', 'true');
    await expect(dialog.getByText('640 by 480 pixels')).toBeVisible();
    // The file's own text is where its text starts; a medium picture is what is offered first.
    await expect(dialog.getByLabel('Alt Text')).toHaveValue(`Alternative text of chosen-${run}.png`);
    await expect(dialog.getByLabel('Size')).toHaveValue('medium');
    await dialog.getByLabel('Alt Text').fill('A "view" <b>of</b> the sea');
    await dialog.getByLabel('Alignment').selectOption('left');
    await dialog.getByLabel('Size').selectOption('thumbnail');
    await insert.click();
    await expect(dialog).toHaveCount(0);

    // In the text: the picture, drawn, with its text, its size and its classes.
    const picture = visual.locator('img');
    await expect(picture).toHaveCount(1);
    await expect(picture).toHaveAttribute('alt', 'A "view" <b>of</b> the sea');
    await expect(picture).toHaveAttribute('width', '150');
    await expect(picture).toHaveAttribute('height', '150');
    await expect(picture).toHaveClass(/alignleft size-thumbnail wp-image-\d+/);
    await expect(picture).toHaveAttribute('src', /^\/kept\/\d+\?size=thumbnail$/);
    await expect.poll(() => picture.evaluate((drawn: HTMLImageElement) => drawn.complete && drawn.naturalWidth > 0)).toBe(true);
    // Its text is text: nothing of it became markup.
    await expect(visual.locator('b')).toHaveCount(0);

    // A file that is no picture goes in as a link, on the Text tab where the cursor is.
    await page.getByRole('tab', { name: 'Text' }).click();
    const source = sourceOf(page);
    await expect(source).toHaveValue(
        /^<p>Before\. <img class="alignleft size-thumbnail wp-image-\d+" src="\/kept\/\d+\?size=thumbnail" alt="A &quot;view&quot; &lt;b&gt;of&lt;\/b&gt; the sea" width="150" height="150"( \/)?><\/p>$/,
    );
    await source.focus();
    await source.evaluate((box: HTMLTextAreaElement) => box.setSelectionRange(box.value.length, box.value.length));
    await add.click();
    await dialog.getByLabel('Search media').fill(`linked-${run}`);
    await dialog.getByRole('button', { name: `linked-${run}`, exact: true }).click();
    // A file that is no picture has nothing to place.
    await expect(dialog.getByLabel('Alignment')).toHaveCount(0);
    await insert.click();
    await expect(source).toHaveValue(new RegExp(`<a href="/kept/\\d+">linked-${run}</a>$`));

    // A file uploaded from the dialog is the one chosen.
    await add.click();
    await dialog.getByRole('tab', { name: 'Upload files' }).click();
    await dialog.locator('input[type=file]').setInputFiles([
        { name: `fresh-${run}.png`, mimeType: 'image/png', buffer: png(100, 80) },
    ]);
    await expect(dialog.getByRole('tab', { name: 'Media Library' })).toHaveAttribute('aria-selected', 'true');
    await expect(dialog.getByRole('button', { name: `fresh-${run}`, exact: true })).toHaveAttribute('aria-pressed', 'true');
    await insert.click();
    await expect(source).toHaveValue(new RegExp(`<img class="alignnone size-medium wp-image-\\d+" src="/kept/\\d+\\?size=medium" alt="Alternative text of fresh-${run}.png" width="300" height="225" />$`));

    // Saved, the text is what was written.
    const answered = page.waitForResponse((response) => response.request().method() === 'POST' && response.url().endsWith('/admin/notes'));
    await page.getByRole('button', { name: 'Publish', exact: true }).click();
    const answer = await answered;
    await answer.request().redirectedTo()?.response();
    await expect(page.getByText('Note added.')).toBeVisible();

    expect(problems).toEqual([]);
});

/** What a copy answers to an upload when every place for one on its way is taken. */
const NO_PLACE = {
    status: 429,
    headers: { 'retry-after': '1' },
    contentType: 'application/json',
    body: JSON.stringify({ error: 'Too many uploads are on their way at the moment. Wait a moment and send this one again.' }),
};

test('an upload that finds no place is sent again by itself', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/files/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();

    // The first try is told to come back, as when two other uploads of this person's are on their way.
    let tries = 0;
    await page.route('**/admin/files/upload', async (route) => {
        tries += 1;
        if (tries === 1) await route.fulfill(NO_PLACE);
        else await route.continue();
    });
    await page.locator('.admin-upload input[type=file]').setInputFiles([
        { name: `again-${run}.png`, mimeType: 'image/png', buffer: png(40, 30) },
    ]);
    const line = page.locator('.admin-uploads li');
    await expect(line.getByRole('link', { name: 'Edit' })).toBeVisible();
    await expect(line).not.toContainText('Too many uploads');
    expect(tries).toBe(2);
});

test('an upload that keeps finding no place is given up after six tries, and says so', async ({ page }) => {
    // The waits between tries add up to half a minute: the page's clock is the test's to move.
    await page.clock.install();
    await signIn(page);
    await page.goto('/admin/files/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();

    let tries = 0;
    await page.route('**/admin/files/upload', async (route) => {
        tries += 1;
        await route.fulfill(NO_PLACE);
    });
    await page.locator('.admin-upload input[type=file]').setInputFiles([
        { name: `never-${run}.png`, mimeType: 'image/png', buffer: png(40, 30) },
    ]);
    const line = page.locator('.admin-uploads li');
    for (const [index, wait] of [1000, 2000, 4000, 8000, 16000].entries()) {
        await expect.poll(() => tries).toBe(index + 1);
        await expect(line.locator('progress')).toHaveCount(1);
        await page.clock.runFor(wait);
    }
    await expect.poll(() => tries).toBe(6);
    await expect(line).toContainText('Too many uploads are on their way. Try this file again in a moment.');
    // And no seventh, however long the page stays open.
    await page.clock.runFor(60_000);
    expect(tries).toBe(6);
});

test('an upload carries the session\'s token, and is taken where the browser says nothing of where it comes from', async ({ page, baseURL }) => {
    // On this machine's own address a browser says by itself that a request comes from the page's own site
    // (`Sec-Fetch-Site`), and the server takes that as proof. Over plain HTTP under any other name it says
    // nothing, and the token the page sends is all the proof there is. So the upload is made there: the same
    // application, asked for by a name (the browser is told where the name leads, in playwright.config.ts).
    const named = `http://admin.example.test:${new URL(baseURL ?? '').port}`;
    await page.goto(`${named}/admin`);
    expect(await page.evaluate(() => window.isSecureContext)).toBe(false);
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await page.goto(`${named}/admin/files/new`);
    await expect(page.getByText('Drop files to upload')).toBeVisible();

    const sent: Record<string, string>[] = [];
    page.on('request', (request) => {
        if (request.method() === 'POST' && request.url().endsWith('/admin/files/upload')) void request.allHeaders().then((headers) => sent.push(headers));
    });
    await page.locator('.admin-upload input[type=file]').setInputFiles([
        { name: `proved-${run}.png`, mimeType: 'image/png', buffer: png(40, 30) },
    ]);
    const line = page.locator('.admin-uploads li');
    await expect(line).toHaveCount(1);
    await expect(line.locator('progress')).toHaveCount(0);
    // The browser said nothing of where the upload came from: this is the case the token is for.
    expect(sent).toHaveLength(1);
    expect(sent[0]?.['sec-fetch-site']).toBeUndefined();
    await expect(line.getByRole('link', { name: 'Edit' })).toBeVisible();
});

test('a column that begins with the highest is turned round by the second click, by keyboard too', async ({ page }) => {
    await signIn(page);
    // Neither the first nor the last one is the biggest.
    const sizes: [string, number][] = [['small', 40], ['big', 90], ['middle', 60]];
    await upload(page, sizes.map(([name, side]) => ({ name: `${name}-size-${run}.png`, buffer: png(side, side) })));
    const list = `/admin/files?mode=list&s=size-${run}`;
    await page.goto(list);
    const shown = page.locator('.wp-list-table .row-title');
    const names = (...of: string[]) => of.map((name) => `${name}-size-${run}.png`);
    const bytes = page.getByRole('columnheader', { name: 'Bytes' });
    const sort = bytes.getByRole('link');
    await expect(shown).toHaveText(names('middle', 'big', 'small'));
    await expect(bytes).not.toHaveAttribute('aria-sort');
    // What a click will do is heard before it is made.
    await expect(sort).toHaveAccessibleName('Bytes Sort descending.');

    await sort.click();
    await expect(page).toHaveURL(`${list}&orderby=size&order=desc`);
    await expect(shown).toHaveText(names('big', 'middle', 'small'));
    await expect(bytes).toHaveAttribute('aria-sort', 'descending');
    await expect(sort).toHaveAccessibleName('Bytes');

    await sort.focus();
    await page.keyboard.press('Enter');
    await expect(page).toHaveURL(`${list}&orderby=size&order=asc`);
    await expect(shown).toHaveText(names('small', 'middle', 'big'));
    await expect(bytes).toHaveAttribute('aria-sort', 'ascending');

    await sort.focus();
    await page.keyboard.press('Enter');
    await expect(page).toHaveURL(`${list}&orderby=size&order=desc`);
    await expect(shown).toHaveText(names('big', 'middle', 'small'));
});
