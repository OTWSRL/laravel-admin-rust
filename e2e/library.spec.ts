// A form that keeps files of the library by their ids, made by a package that knows nothing of the library: the
// example site's Covers, with a field for any file and a field for a picture.

import { deflateSync, crc32 } from 'node:zlib';
import { expect, test, type Locator, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/** Names no earlier run of these tests left behind: the files and the covers are kept while the server runs. */
const run = Date.now().toString(36);

async function signIn(page: Page, email = 'admin@example.test') {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** A PNG of one colour, 64 by 48. */
function png(): Buffer {
    const chunk = (kind: string, data: Buffer) => {
        const body = Buffer.concat([Buffer.from(kind, 'latin1'), data]);
        const [length, sum] = [Buffer.alloc(4), Buffer.alloc(4)];
        length.writeUInt32BE(data.length);
        sum.writeUInt32BE(crc32(body) >>> 0);

        return Buffer.concat([length, body, sum]);
    };
    const header = Buffer.alloc(13);
    header.writeUInt32BE(64, 0);
    header.writeUInt32BE(48, 4);
    header.set([8, 2, 0, 0, 0], 8);
    const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(64 * 3, 0x44)]);

    return Buffer.concat([
        Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
        chunk('IHDR', header),
        chunk('IDAT', deflateSync(Buffer.concat(Array.from({ length: 48 }, () => row)))),
        chunk('IEND', Buffer.alloc(0)),
    ]);
}

const PDF = Buffer.from('%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n');

const sendable = (name: string) => ({
    name,
    mimeType: name.endsWith('.pdf') ? 'application/pdf' : 'image/png',
    buffer: name.endsWith('.pdf') ? PDF : png(),
});

/** Puts files into the library, on its upload screen. */
async function upload(page: Page, ...names: string[]) {
    await page.goto('/admin/files/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await page.locator('.admin-upload input[type=file]').setInputFiles(names.map(sendable));
    await expect(page.locator('.admin-uploads').getByRole('link', { name: 'Edit' })).toHaveCount(names.length);
}

/** One of the form's two fields, by its label, and the library it opens. */
function field(page: Page, label: 'File' | 'Picture') {
    const all = page.getByRole('group', { name: label, exact: true });
    const dialog = page.getByRole('dialog', { name: label });
    // The field for a picture words its own buttons. The other has the admin's words.
    const [select, replace, remove] =
        label === 'Picture' ? (['Set picture', 'Replace picture', 'Remove picture'] as const) : (['Select', 'Replace', 'Remove'] as const);

    return {
        all,
        picture: all.locator('img'),
        select: all.getByRole('button', { name: select, exact: true }),
        replace: all.getByRole('button', { name: replace, exact: true }),
        remove: all.getByRole('button', { name: remove, exact: true }),
        dialog,
        tile: (name: string) => dialog.getByRole('button', { name, exact: true }),
        take: dialog.getByRole('button', { name: select, exact: true }),
    };
}

/**
 * Searches the library, and waits for its answer: one that is still on its way when the form is saved comes between
 * that and the page it leads to, and takes the notice, which is shown once.
 */
async function search(page: Page, dialog: Locator, text: string) {
    const answered = page.waitForResponse((response) => {
        const asked = new URL(response.url());

        return asked.pathname.endsWith('/pick') && asked.searchParams.get('s') === text;
    });
    await dialog.getByLabel('Search media').fill(text);
    await (await answered).finished();
}

/** Saves the form, and gives what was sent for its fields once the page it leads to is in. */
async function save(page: Page, button: string, said: string): Promise<Record<string, string>> {
    const answered = page.waitForResponse((response) => ['POST', 'PUT'].includes(response.request().method()));
    await page.getByRole('button', { name: button }).click();
    const answer = await answered;
    await answer.request().redirectedTo()?.response();
    await expect(page.getByRole('status').filter({ hasText: said })).toBeVisible();

    return answer.request().postDataJSON().values;
}

/** The form of the cover named `name`, loaded as a document. */
async function open(page: Page, name: string) {
    await page.goto('/admin/covers');
    await page.getByRole('link', { name: `Edit ${name}` }).click();
    await expect(page.getByRole('heading', { name: 'Edit Cover', level: 1 })).toBeVisible();
    await expect(page.getByLabel('Name')).toHaveValue(name);
}

test('a picture is chosen from the library\'s pictures, shown, replaced and removed', async ({ page }) => {
    await signIn(page);
    const [hills, terms, sea] = [`hills-${run}`, `terms-${run}`, `sea-${run}`];
    await upload(page, `${hills}.png`, `${terms}.pdf`, `${sea}.png`);
    const name = `Chosen ${run}`;
    await page.goto('/admin/covers/new');
    await page.getByLabel('Name').fill(name);
    const picture = field(page, 'Picture');
    await expect(picture.remove).toHaveCount(0);

    // The library of the field for any file has all three, and its own choice of what to list.
    const file = field(page, 'File');
    await file.select.click();
    await search(page, file.dialog, run);
    await expect(file.tile(terms)).toBeVisible();
    await expect(file.tile(hills)).toBeVisible();
    await expect(file.dialog.getByLabel('Filter by kind')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(file.dialog).toHaveCount(0);

    // The library of the field for a picture has the two pictures, and nothing to choose by kind.
    await picture.select.click();
    await search(page, picture.dialog, run);
    await expect(picture.tile(hills)).toBeVisible();
    await expect(picture.tile(sea)).toBeVisible();
    await expect(picture.tile(terms)).toHaveCount(0);
    await expect(picture.dialog.getByLabel('Filter by kind')).toHaveCount(0);
    await picture.tile(hills).click();
    await picture.take.click();
    await expect(picture.dialog).toHaveCount(0);
    await expect(picture.picture).toHaveAttribute('alt', `Alternative text of ${hills}.png`);
    const first = await save(page, 'Add Cover', 'Cover added.');
    expect(first.picture).toMatch(/^\d+$/);
    expect(first.file).toBe('');

    // Kept: the record's form shows it. Another takes its place.
    await open(page, name);
    await expect(picture.picture).toHaveAttribute('alt', `Alternative text of ${hills}.png`);
    await expect.poll(() => picture.picture.evaluate((drawn: HTMLImageElement) => drawn.complete && drawn.naturalWidth)).toBe(64);
    await picture.replace.click();
    await picture.tile(sea).click();
    await picture.take.click();
    await expect(picture.picture).toHaveAttribute('alt', `Alternative text of ${sea}.png`);
    // In a box as narrow as those at the side, a button that has no room beside the other goes under it, in one piece.
    await picture.all.evaluate((box) => void (box.style.width = '180px'));
    const [other, removing] = [(await picture.replace.boundingBox())!, (await picture.remove.boundingBox())!];
    expect(removing.y).toBeGreaterThanOrEqual(other.y + other.height);
    expect(removing.height).toBeLessThan(25);
    const second = await save(page, 'Update Cover', 'Cover updated.');
    expect(second.picture).toMatch(/^\d+$/);
    expect(second.picture).not.toBe(first.picture);

    // And removed.
    await open(page, name);
    await expect(picture.picture).toHaveAttribute('alt', `Alternative text of ${sea}.png`);
    await picture.remove.click();
    await expect(picture.picture).toHaveCount(0);
    await expect(picture.select).toBeVisible();
    expect((await save(page, 'Update Cover', 'Cover updated.')).picture).toBe('');
    await open(page, name);
    await expect(picture.select).toBeVisible();
    await expect(picture.picture).toHaveCount(0);
});

test('a file uploaded where a picture is chosen is chosen when it is one, and otherwise says that it is not', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/covers/new');
    await page.getByLabel('Name').fill(`Uploaded ${run}`);
    const picture = field(page, 'Picture');
    await picture.select.click();
    await picture.dialog.getByRole('tab', { name: 'Upload files' }).click();
    const box = picture.dialog.locator('input[type=file]');
    await expect(box).toHaveAttribute('accept', 'image/*');

    // A paper dropped on the box goes into the library, and is not what the field takes.
    await page.evaluate(
        ({ name, bytes }) => {
            const carried = new DataTransfer();
            carried.items.add(new File([new Uint8Array(bytes)], name, { type: 'application/pdf' }));
            document.querySelector('.admin-picker .admin-drop')?.dispatchEvent(new DragEvent('drop', { dataTransfer: carried, bubbles: true, cancelable: true }));
        },
        { name: `paper-${run}.pdf`, bytes: [...PDF] },
    );
    await expect(picture.dialog.locator('.admin-uploads')).toContainText('Uploaded, but it is not a picture, so it can’t be chosen here.');
    await expect(picture.dialog.getByRole('tab', { name: 'Upload files' })).toHaveAttribute('aria-selected', 'true');
    await expect(picture.take).toBeDisabled();

    await box.setInputFiles([sendable(`fresh-${run}.png`)]);
    await expect(picture.dialog.getByRole('tab', { name: 'Media Library' })).toHaveAttribute('aria-selected', 'true');
    await expect(picture.tile(`fresh-${run}`)).toHaveAttribute('aria-pressed', 'true');
    await picture.take.click();
    await expect(picture.picture).toHaveAttribute('alt', `Alternative text of fresh-${run}.png`);
    expect((await save(page, 'Add Cover', 'Cover added.')).picture).toMatch(/^\d+$/);
});

/** How a control or a text is drawn: what the page's own and the dialog's have to share. */
const drawn = (one: Locator, ...properties: string[]) =>
    one.evaluate((element, names) => names.map((name) => `${name}: ${getComputedStyle(element).getPropertyValue(name)}`), properties);

test('the library\'s dialog is drawn as the page is, in the admin\'s own colour', async ({ page }) => {
    await signIn(page);
    const name = `drawn-${run}`;
    await upload(page, `${name}.png`);
    const [button, box, colour] = [
        ['font-family', 'font-size', 'font-weight', 'line-height', 'min-height', 'padding', 'border-radius', 'background-color', 'color'],
        ['font-family', 'font-size', 'min-height', 'border', 'border-radius', 'background-color', 'color'],
        'rgb(10, 125, 92)',
    ];
    for (const [form, titled, takes] of [
        ['covers', 'Picture', 'Set picture'],
        ['notes', 'Add Media', 'Insert into post'],
    ] as const) {
        await page.goto(`/admin/${form}/new`);
        // As the admin is given a brand's colour: on its root.
        await page.locator('.cms-admin').evaluate((root, brand) => (root as HTMLElement).style.setProperty('--wp-highlight', brand), colour);
        await (form === 'covers' ? field(page, 'Picture').select : page.getByRole('button', { name: titled })).click();
        const dialog = page.getByRole('dialog', { name: titled });
        const tile = dialog.getByRole('button', { name, exact: true });
        await expect(tile).toBeVisible();
        await tile.click();

        const root = page.locator('.cms-admin');
        expect(await drawn(dialog, 'font-family', 'font-size')).toEqual(await drawn(root, 'font-family', 'font-size'));
        const upload = dialog.getByRole('tab', { name: 'Upload files' });
        for (const part of [dialog.getByRole('heading', { level: 1 }), upload, tile, dialog.getByRole('button', { name: 'Close dialog' })]) {
            expect(await drawn(part, 'font-family')).toEqual(await drawn(root, 'font-family'));
        }
        // The button that takes what is chosen is the button that saves the form, and a box is a box of the form.
        const save = page.locator('form button[type=submit].button-primary');
        expect(await drawn(dialog.getByRole('button', { name: takes, exact: true }), ...button)).toEqual(await drawn(save, ...button));
        if (form === 'covers') {
            expect(await drawn(dialog.getByLabel('Search media'), ...box)).toEqual(await drawn(page.getByLabel('Name'), ...box));
        } else {
            for (const select of ['Filter by kind', 'Alignment']) {
                expect(await drawn(dialog.getByLabel(select), ...box)).toEqual(await drawn(dialog.getByLabel('Search media'), ...box));
            }
        }
        // The tab to go to has the colour of the admin's links.
        expect(await drawn(upload, 'color')).toEqual([`color: ${colour}`]);
        await page.keyboard.press('Escape');
        await expect(dialog).toHaveCount(0);
    }
});

test('the library\'s dialog keeps the keyboard, and Enter in it sends no form', async ({ page }) => {
    const wrong: string[] = [];
    page.on('console', (line) => void (line.type() === 'error' && wrong.push(line.text())));
    page.on('pageerror', (error) => void wrong.push(error.message));
    await signIn(page);
    await upload(page, `kept-in-${run}.png`);
    await page.goto('/admin/covers/new');
    await page.getByLabel('Name').fill(`Not saved ${run}`);
    const sent: string[] = [];
    page.on('request', (request) => void (request.method() === 'GET' || sent.push(request.url())));
    const picture = field(page, 'Picture');
    const height = await page.evaluate(() => document.documentElement.scrollHeight);
    // By the keyboard: a click gives a button the focus in two engines of the three.
    await picture.select.focus();
    await page.keyboard.press('Enter');
    await expect(picture.tile(`kept-in-${run}`)).toBeVisible();
    // It takes no room in the page behind it, and stands over all of it.
    expect(await page.evaluate(() => document.documentElement.scrollHeight)).toBe(height);
    expect(await picture.dialog.evaluate((dialog) => {
        const { left, top, width } = dialog.getBoundingClientRect();
        const over = [[left + 5, top + 5], [left + width - 5, top + 5], [5, 5]].map(([x, y]) => document.elementFromPoint(x!, y!));

        return over.map((element) => (element?.closest('.admin-picker') ? 'dialog' : element?.className));
    })).toEqual(['dialog', 'dialog', 'admin-picker-back']);

    // Round from the last thing in it to the first, and back.
    const close = picture.dialog.getByRole('button', { name: 'Close dialog' });
    await picture.tile(`kept-in-${run}`).click();
    await picture.take.focus();
    await page.keyboard.press('Tab');
    await expect(close).toBeFocused();
    await page.keyboard.press('Shift+Tab');
    await expect(picture.take).toBeFocused();

    await picture.dialog.getByLabel('Search media').fill('kept-in');
    await page.keyboard.press('Enter');
    await page.waitForTimeout(500);
    await expect(picture.dialog).toBeVisible();
    expect(new URL(page.url()).pathname).toBe('/admin/covers/new');
    expect(sent).toEqual([]);

    // Escape closes the dialog alone, and gives the keyboard back to the button that opened it.
    await page.keyboard.press('Escape');
    await expect(picture.dialog).toHaveCount(0);
    await expect(picture.select).toBeFocused();
    await expect(page.getByLabel('Name')).toHaveValue(`Not saved ${run}`);
    expect(wrong).toEqual([]);
});

test('a library that was closed is asked for nothing more', async ({ page }) => {
    await signIn(page);
    const name = `quick-${run}`;
    await upload(page, `${name}.png`);
    await page.goto('/admin/covers/new');
    const picture = field(page, 'Picture');
    await picture.select.click();
    await expect(picture.tile(name)).toBeVisible();
    // Chosen before the search that was typed is sent, which waits a moment for the next letter. A question that
    // goes out afterwards takes the notice of a save made meanwhile.
    await picture.dialog.getByLabel('Search media').fill(name);
    await picture.tile(name).click();
    await picture.take.click();
    await expect(picture.dialog).toHaveCount(0);
    const asked: string[] = [];
    page.on('request', (request) => void (new URL(request.url()).pathname.endsWith('/pick') && asked.push(request.url())));
    await page.waitForTimeout(600);
    expect(asked).toEqual([]);
});

test('a picture that was deleted leaves its field empty, and a save keeps what was typed and lets go of it', async ({ page, context }) => {
    await signIn(page);
    const [gone, name] = [`gone-${run}`, `Without ${run}`];
    await upload(page, `${gone}.png`);
    await page.goto('/admin/covers/new');
    await page.getByLabel('Name').fill(name);
    const picture = field(page, 'Picture');
    await picture.select.click();
    await picture.tile(gone).click();
    await picture.take.click();
    const held = (await save(page, 'Add Cover', 'Cover added.')).picture;

    // Deleted while the form stands open: what was typed there is saved all the same.
    await open(page, name);
    await expect(picture.picture).toBeVisible();
    const other = await context.newPage();
    await other.goto(`/admin/files?s=${gone}`);
    other.once('dialog', (dialog) => void dialog.accept());
    await other.getByLabel(`Select ${gone}`).check();
    await other.getByLabel('Select bulk action').selectOption('delete');
    await other.getByRole('button', { name: 'Apply' }).click();
    await expect(other.getByText('File permanently deleted.')).toBeVisible();
    await other.close();
    await page.getByLabel('Name').fill(`${name}, renamed`);
    expect((await save(page, 'Update Cover', 'Cover updated.')).picture).toBe(held);

    // Opened again, the field is empty, with nothing to remove: a save sends it empty.
    await open(page, `${name}, renamed`);
    await expect(picture.select).toBeVisible();
    await expect(picture.remove).toHaveCount(0);
    await expect(picture.picture).toHaveCount(0);
    // Nobody took it off here, so whoever leaves has nothing to lose.
    const asked: string[] = [];
    page.on('dialog', (dialog) => void (asked.push(dialog.type()), dialog.accept()));
    await page.getByRole('link', { name: 'All Covers' }).click();
    await expect(page.getByRole('heading', { name: 'Covers', level: 1 })).toBeVisible();
    expect(asked).toEqual([]);
    await open(page, `${name}, renamed`);
    await expect(picture.select).toBeVisible();
    expect((await save(page, 'Update Cover', 'Cover updated.')).picture).toBe('');
});

test('someone who may not see the library has no field for it, and their save leaves the file where it is', async ({ page, browser, baseURL }) => {
    await signIn(page);
    const [kept, name] = [`kept-${run}`, `Kept ${run}`];
    await upload(page, `${kept}.png`);
    await page.goto('/admin/covers/new');
    await page.getByLabel('Name').fill(name);
    const picture = field(page, 'Picture');
    await picture.select.click();
    await picture.tile(kept).click();
    await picture.take.click();
    await save(page, 'Add Cover', 'Cover added.');

    // Cara makes covers and may not see the library.
    const hers = await (await browser.newContext({ baseURL })).newPage();
    await signIn(hers, 'cara@example.test');
    await open(hers, name);
    await expect(hers.getByRole('group', { name: 'Picture', exact: true })).toHaveCount(0);
    await expect(hers.getByText('Picture', { exact: true })).toHaveCount(0);
    await hers.getByLabel('Name').fill(`${name}, by Cara`);
    expect(await save(hers, 'Update Cover', 'Cover updated.')).toEqual({ name: `${name}, by Cara` });
    await hers.context().close();

    await open(page, `${name}, by Cara`);
    await expect(picture.picture).toHaveAttribute('alt', `Alternative text of ${kept}.png`);
});
