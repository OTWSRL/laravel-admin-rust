// A file of the library in a box that a package has on another package's form: the example site's "What it cost", with any
// file, on the door signs and beside the list of shelves, and "Sharing", with a picture, at the side of a bookmark.

import { deflateSync, crc32 } from 'node:zlib';
import { expect, test, type Locator, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { editorStands } from './still';

/** Names no other engine's run left behind: the files and the records are kept while the server runs. */
const run = Date.now().toString(36);

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Everything a script failed at, and every word of the browser's about something it refused. */
function errors(page: Page): string[] {
    const heard: string[] = [];
    page.on('pageerror', (error) => heard.push(String(error)));
    page.on('console', (message) => {
        if (message.type() === 'error' && /content security policy/i.test(message.text())) heard.push(message.text());
    });

    return heard;
}

/** The admin's files that draw a part of a page, fetched since: each time one came over the wire. */
function files(page: Page): string[] {
    const fetched: string[] = [];
    page.on('request', (request) => {
        const file = /^\/vendor\/admin\/(box|box-files|media)\.js$/.exec(new URL(request.url()).pathname);
        if (file) fetched.push(file[1]!);
    });

    return fetched;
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

/** The field for a file, by its label, and the library it opens. */
function field(page: Page, label: string) {
    const all = page.getByRole('group', { name: label, exact: true });
    const dialog = page.getByRole('dialog', { name: label });

    return {
        all,
        dialog,
        picture: all.locator('img'),
        button: (name: string) => all.getByRole('button', { name, exact: true }),
        tile: (name: string) => dialog.getByRole('button', { name, exact: true }),
    };
}

/** Opens the library with `button`, and takes the file `name` from it. */
async function choose(page: Page, label: string, button: string, name: string, take: string) {
    const { dialog, tile, button: named } = field(page, label);
    await named(button).click();
    const answered = page.waitForResponse((response) => {
        const asked = new URL(response.url());

        return asked.pathname.endsWith('/pick') && asked.searchParams.get('s') === name;
    });
    await dialog.getByLabel('Search media').fill(name);
    await (await answered).finished();
    await tile(name).click();
    await dialog.getByRole('button', { name: take, exact: true }).click();
    await expect(dialog).toHaveCount(0);
}

/** Whether the browser drew the picture. */
const isDrawn = (picture: Locator) => picture.evaluate((image: HTMLImageElement) => image.complete && image.naturalWidth > 0);

const paid = (page: Page) => page.getByLabel('Paid');
const row = (page: Page, name: string) => page.getByRole('row').filter({ hasText: name });

test('a file is chosen in a box, stays while something else is wrong, and is saved with the form', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await upload(page, `bill-${run}.pdf`, `scan-${run}.png`);
    const room = `Office ${run}`;
    await page.goto('/admin/signs/new');
    await page.getByRole('textbox', { name: 'Room' }).fill(room);
    await page.getByLabel('Words').fill('Knock first.');
    const receipt = field(page, 'Receipt');
    await expect(receipt.button('Remove')).toHaveCount(0);
    await choose(page, 'Receipt', 'Select', `bill-${run}`, 'Select');
    await expect(receipt.all.getByRole('link', { name: `bill-${run}.pdf` })).toBeVisible();

    // The amount is refused, and the file is still the one that was chosen.
    await paid(page).fill('a lot');
    await editorStands(page);
    await page.getByRole('button', { name: 'Add Sign' }).click();
    await expect(page.getByText('Enter a whole number for Paid, in the digits 0 to 9.')).toBeVisible();
    await expect(receipt.all.getByRole('link', { name: `bill-${run}.pdf` })).toBeVisible();
    await paid(page).fill('12');
    await page.getByRole('button', { name: 'Add Sign' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign added.');

    // Shown from what is stored, replaced, and taken off.
    await page.goto('/admin/signs');
    await page.getByRole('link', { name: `Edit ${room}`, exact: true }).click();
    await expect(receipt.all.getByRole('link', { name: `bill-${run}.pdf` })).toBeVisible();
    await expect(paid(page)).toHaveValue('12');
    await choose(page, 'Receipt', 'Replace', `scan-${run}`, 'Select');
    await expect(receipt.picture).toBeVisible();
    await editorStands(page);
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign updated.');
    await expect(receipt.picture).toHaveAttribute('alt', new RegExp(`scan-${run}`));
    expect(await isDrawn(receipt.picture)).toBe(true);
    await receipt.button('Remove').click();
    await expect(receipt.picture).toHaveCount(0);
    // The words of the save before are still there, so it's the server's answer to this one that is waited for.
    const answered = page.waitForResponse((response) => response.request().method() === 'PUT' && /\/signs\//.test(response.url()));
    await page.getByRole('button', { name: 'Update Sign' }).click();
    expect((await answered).status()).toBe(303);
    await page.reload();
    await expect(receipt.button('Select')).toBeVisible();
    await expect(paid(page)).toHaveValue('12');
    expect(heard).toEqual([]);
});

test('a file that the server refuses is said to be wrong at its field, and another can be chosen', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await upload(page, `lost-${run}.pdf`, `kept-${run}.pdf`);
    await page.goto('/admin/signs/new');
    const room = `Attic ${run}`;
    await page.getByRole('textbox', { name: 'Room' }).fill(room);
    await page.getByLabel('Words').fill('Knock first.');
    await choose(page, 'Receipt', 'Select', `lost-${run}`, 'Select');
    // It goes from the library before the form is saved.
    const other = await page.context().newPage();
    await other.goto(`/admin/files?s=lost-${run}`);
    other.once('dialog', (dialog) => void dialog.accept());
    await other.getByLabel(`Select lost-${run}`).check();
    await other.getByLabel('Select bulk action').selectOption('delete');
    await other.getByRole('button', { name: 'Apply' }).click();
    await expect(other.getByText('File permanently deleted.')).toBeVisible();
    await other.close();
    await editorStands(page);
    await page.getByRole('button', { name: 'Add Sign' }).click();
    const wrong = page.getByRole('alert').filter({ hasText: 'Choose a file for Receipt from the library.' });
    await expect(wrong).toBeVisible();
    await choose(page, 'Receipt', 'Replace', `kept-${run}`, 'Select');
    await page.getByRole('button', { name: 'Add Sign' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign added.');
    expect(heard).toEqual([]);
});

test('a file that was chosen stays while an autosave makes the form that of a draft', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await upload(page, `early-${run}.pdf`);
    await page.clock.install();
    await page.goto('/admin/signs/new');
    const room = `Tower ${run}`;
    await page.getByRole('textbox', { name: 'Room' }).fill(room);
    await page.getByLabel('Words').fill('Knock first.');
    const { dialog, tile, button, all } = field(page, 'Receipt');
    await button('Select').click();
    await page.clock.runFor(1000);
    await tile(`early-${run}`).click();
    await dialog.getByRole('button', { name: 'Select', exact: true }).click();
    const kept = page.waitForRequest((request) => request.url().endsWith('/autosave'));
    await page.clock.runFor(61_000);
    // What is chosen in a box is in no autosave.
    expect(JSON.stringify((await kept).postDataJSON())).not.toContain('receipt');
    await expect(page).toHaveURL(/\/admin\/signs\/\d+\/edit$/);
    await expect(all.getByRole('link', { name: `early-${run}.pdf` })).toBeVisible();
    await editorStands(page);
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign updated.');
    await page.reload();
    await expect(all.getByRole('link', { name: `early-${run}.pdf` })).toBeVisible();
    expect(heard).toEqual([]);
});

test('a box beside a list takes a file, and is empty again for the next record', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    // From the site's other address: no field of the form's own names the place of its pictures.
    await upload(page, `far-${run}.png`);
    await page.goto(`/admin/shelves?s=${run}`);
    const form = page.locator('.col-left form');
    const name = `${run} oak`;
    await form.getByLabel('Name').fill(name);
    await choose(page, 'Receipt', 'Select', `far-${run}`, 'Select');
    const receipt = field(page, 'Receipt');
    await expect(receipt.picture).toBeVisible();
    await expect.poll(() => isDrawn(receipt.picture)).toBe(true);
    const [of, all] = [(await receipt.all.boundingBox())!, (await form.boundingBox())!];
    expect(of.x + of.width).toBeLessThanOrEqual(all.x + all.width + 1);
    await form.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(row(page, name)).toBeVisible();
    await expect(receipt.picture).toHaveCount(0);
    await expect(receipt.button('Select')).toBeVisible();
    await page.getByRole('link', { name: `Edit ${name}`, exact: true }).click();
    await expect(receipt.picture).toBeVisible();
    await expect.poll(() => isDrawn(receipt.picture)).toBe(true);
    expect(heard).toEqual([]);
});

test('a picture stands in a box at the side, on a phone under the text, and only pictures are offered', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await upload(page, `far-side-${run}.png`, `paper-${run}.pdf`);
    // By a click in the menu: the form's picture comes from another site, so its page is loaded for it.
    await page.getByRole('navigation').getByRole('link', { name: 'Bookmarks', exact: true }).click();
    await page.getByRole('link', { name: 'Add Bookmark' }).first().click();
    const title = `Shared ${run}`;
    await page.getByLabel('Title').fill(title);
    const picture = field(page, 'Shared picture');
    await picture.button('Set picture').click();
    await picture.dialog.getByLabel('Search media').fill(`paper-${run}`);
    await expect(picture.dialog.getByText('No media files found.')).toBeVisible();
    await page.keyboard.press('Escape');
    await choose(page, 'Shared picture', 'Set picture', `far-side-${run}`, 'Set picture');
    await expect.poll(() => isDrawn(picture.picture)).toBe(true);
    const fits = async (into: string) => {
        const [drawn, column] = [(await picture.picture.boundingBox())!, (await page.locator(into).boundingBox())!];
        expect(drawn.x).toBeGreaterThanOrEqual(column.x);
        expect(drawn.x + drawn.width).toBeLessThanOrEqual(column.x + column.width);
    };
    await fits('#postbox-container-1');
    await page.setViewportSize({ width: 390, height: 844 });
    await fits('#postbox-container-1');
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
    await page.setViewportSize({ width: 1280, height: 720 });
    await page.getByRole('button', { name: 'Add Bookmark' }).click();
    await expect(page.locator('.notice-success')).toContainText('Bookmark added.');
    await page.getByRole('link', { name: `Edit ${title}`, exact: true }).click();
    await expect.poll(() => isDrawn(picture.picture)).toBe(true);

    // Nothing was changed: the form leaves without a question, and the box is sent as untouched.
    await picture.button('Remove picture').click();
    await choose(page, 'Shared picture', 'Set picture', `far-side-${run}`, 'Set picture');
    const sent = page.waitForRequest((request) => request.method() === 'PUT');
    await page.getByRole('button', { name: 'Update Bookmark' }).click();
    expect((await sent).postDataJSON().values['box-sharing']).toBe('');
    await expect(page.locator('.notice-success')).toContainText('Bookmark updated.');
    expect(heard).toEqual([]);
});

test('what is for files is fetched for a box with one, once, and for no other', async ({ page }) => {
    await signIn(page);
    const fetched = files(page);
    // Two boxes, and no file in either.
    await page.goto('/admin/notes/new');
    await expect(page.getByRole('group', { name: 'Sources' })).toBeVisible();
    await expect(page.getByRole('group', { name: 'Reminder' })).toBeVisible();
    expect(fetched).toEqual(['box']);

    // The box draws its field with the script that draws a form's own.
    fetched.length = 0;
    await page.goto('/admin/bookmarks/new');
    await expect(field(page, 'Shared picture').button('Set picture')).toBeVisible();
    expect(fetched.sort()).toEqual(['box-files', 'media']);
});

test('without the script that draws files, the box says the rest and loses nothing', async ({ page }) => {
    await signIn(page);
    await upload(page, `safe-${run}.pdf`);
    await page.goto(`/admin/shelves?s=${run}`);
    const name = `${run} pine`;
    await page.locator('.col-left form').getByLabel('Name').fill(name);
    await choose(page, 'Receipt', 'Select', `safe-${run}`, 'Select');
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(row(page, name)).toBeVisible();
    await page.route('**/vendor/admin/media.js*', (route) => route.abort());
    await page.getByRole('link', { name: `Edit ${name}`, exact: true }).click();
    // The list has such a box beside it too.
    await expect(page.getByRole('heading', { name: 'Edit Shelf', level: 1 })).toBeVisible();
    await paid(page).fill('7');
    await page.getByRole('button', { name: 'Update Shelf' }).click();
    await expect(page.locator('.notice-success')).toContainText('Shelf updated.');
    await page.unroute('**/vendor/admin/media.js*');
    await page.reload();
    await expect(paid(page)).toHaveValue('7');
    await expect(field(page, 'Receipt').all.getByRole('link', { name: `safe-${run}.pdf` })).toBeVisible();
});

test('while an older copy of the application answers beside a newer one, a box with a file is missing and loses nothing', async ({ page }) => {
    await signIn(page);
    await upload(page, `old-${run}.pdf`);
    await page.goto(`/admin/shelves?s=${run}`);
    const name = `${run} teak`;
    await page.locator('.col-left form').getByLabel('Name').fill(name);
    await paid(page).fill('7');
    await choose(page, 'Receipt', 'Select', `old-${run}`, 'Select');
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(row(page, name)).toBeVisible();
    // The older one has no such file.
    let asked = 0;
    await page.route('**/vendor/admin/box-files.js*', (route) => {
        asked += 1;

        return route.fulfill({ status: 404, contentType: 'text/html', body: 'Not Found' });
    });
    await page.reload();
    await page.getByRole('link', { name: `Edit ${name}`, exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Edit Shelf', level: 1 })).toBeVisible();
    await expect.poll(() => asked).toBeGreaterThan(0);
    await expect(paid(page)).toHaveCount(0);
    await page.getByLabel('Note', { exact: true }).fill('By the window.');
    await page.getByRole('button', { name: 'Update Shelf' }).click();
    await expect(page.locator('.notice-success')).toContainText('Shelf updated.');
    await page.unroute('**/vendor/admin/box-files.js*');
    await page.reload();
    await expect(page.getByLabel('Note', { exact: true })).toHaveValue('By the window.');
    await expect(paid(page)).toHaveValue('7');
    await expect(field(page, 'Receipt').all.getByRole('link', { name: `old-${run}.pdf` })).toBeVisible();
});
