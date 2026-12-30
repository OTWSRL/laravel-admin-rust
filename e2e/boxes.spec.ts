import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { editorStands } from './still';

/**
 * A box and a column that one package adds to the screens of two others: who has the key to a room with a door sign,
 * whose form has a history, is kept while somebody types and has a preview, and to a shelf, which is added beside its
 * list.
 */

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Everything a script failed at. */
function errors(page: Page): string[] {
    const heard: string[] = [];
    page.on('pageerror', (error) => heard.push(String(error)));

    return heard;
}

/** The files that draw parts of a page, fetched since. */
function files(page: Page): string[] {
    const fetched: string[] = [];
    page.on('request', (request) => {
        const { pathname } = new URL(request.url());
        if (/^\/vendor\/admin\/(box|panels)\.js$/.test(pathname)) fetched.push(pathname);
    });

    return fetched;
}

/** A name no other engine's run left behind: the records are kept while the server runs. */
const run = Date.now().toString(36);
/** The number of a card that is this run's alone. */
const card = (one: number) => `${run.slice(-6)}-${one}`;

const box = (page: Page) => page.getByRole('group', { name: 'Lock and key' });
const row = (page: Page, name: string) => page.getByRole('row').filter({ hasText: name });

test('a box stands on the form, is saved with it, and its column on the list says what is in it', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    // The Dashboard draws its own boxes with a file of its own. What the form fetches is counted from there on.
    await expect(page.getByText(/\d+ printed pages?/)).toBeVisible();
    const fetched = files(page);
    const room = `Vault ${run}`;
    await page.goto('/admin/signs/new');
    await page.getByRole('textbox', { name: 'Room' }).fill(room);
    await page.getByLabel('Words').fill('Nobody is in.');
    const opens = box(page).getByLabel('Opens with');
    await expect(opens).toHaveValue('none');
    await expect(box(page).getByText('Revisions, autosaves and previews leave this box out.')).toBeVisible();
    await expect(box(page).getByLabel('Who has it')).toBeHidden();
    await opens.selectOption('A card');
    await expect(box(page).getByLabel('Who has it')).toBeVisible();

    // What is wrong stands at its field, and what was typed stays: in the box, and in the form.
    await box(page).getByLabel('Who has it').fill('Ada');
    await editorStands(page);
    await page.getByRole('button', { name: 'Add Sign' }).click();
    const number = box(page).getByLabel('Number of the card');
    await expect(box(page).getByRole('alert').filter({ visible: true })).toHaveText('Number of the card is required.');
    await expect(number).toHaveAttribute('aria-invalid', 'true');
    await expect(box(page).getByLabel('Who has it')).toHaveValue('Ada');
    await expect(page.getByLabel('Words')).toHaveValue('Nobody is in.');
    await number.fill(card(1));
    await page.getByRole('button', { name: 'Add Sign' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign added.');

    await page.goto('/admin/signs');
    await expect(page.getByRole('columnheader', { name: 'Key' }).first()).toBeVisible();
    await expect(row(page, room)).toContainText('Ada');
    await page.getByRole('link', { name: `Edit ${room}`, exact: true }).click();
    await expect(number).toHaveValue(card(1));

    // The box alone is changed, and the form shows it as it was stored.
    await box(page).getByLabel('Who has it').fill(' Grace ');
    await editorStands(page);
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign updated.');
    await expect(box(page).getByLabel('Who has it')).toHaveValue('Grace');

    // The package's own no, from inside the change.
    await page.goto('/admin/signs/0/edit');
    await editorStands(page);
    await opens.selectOption('A card');
    await number.fill(card(1));
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(box(page).getByRole('alert').filter({ visible: true })).toHaveText('That card opens another door.');
    await page.reload();
    await expect(opens).toHaveValue('none');
    expect(fetched.length).toBeGreaterThan(0);
    expect(new Set(fetched)).toEqual(new Set(['/vendor/admin/box.js']));
    expect(heard).toEqual([]);
});

test('what is typed into a box stays while an autosave makes the form that of a draft, and is saved with it', async ({
    page,
}) => {
    const heard = errors(page);
    await page.clock.install();
    await signIn(page);
    await page.goto('/admin/signs/new');
    const room = `Cellar ${run}`;
    await page.getByRole('textbox', { name: 'Room' }).fill(room);
    const holder = box(page).getByLabel('Who has it');
    await box(page).getByLabel('Opens with').selectOption('A key');
    await holder.fill('Grace');
    await holder.press('End');
    await page.clock.runFor(100);
    const kept = page.waitForRequest((request) => request.url().endsWith('/autosave'));
    await page.clock.runFor(61_000);
    // The words of the box are in no autosave.
    expect(JSON.stringify((await kept).postDataJSON())).not.toContain('Grace');
    await expect(page).toHaveURL(/\/admin\/signs\/\d+\/edit$/);
    await expect(page.locator('.autosave-message')).toContainText('Draft saved at ');
    await expect(holder).toHaveValue('Grace');
    await expect(holder).toBeFocused();
    await page.keyboard.type(' H.');
    await expect(holder).toHaveValue('Grace H.');

    for (const words of ['Mind the step.', 'Mind the steps.']) {
        await page.getByLabel('Words').fill(words);
        await editorStands(page);
        await page.getByRole('button', { name: 'Update Sign' }).click();
        await expect(page.locator('.notice-success')).toContainText('Sign updated.');
        await page.reload();
        await expect(holder).toHaveValue('Grace H.');
    }

    // An earlier version that is restored leaves it as it is, and says so by its name.
    await page.goto(page.url().replace(/edit$/, 'revisions'));
    await page.getByRole('button', { name: 'Previous' }).click();
    await page.getByRole('button', { name: 'Restore This Revision' }).click();
    await expect(page.locator('.notice-success')).toContainText('“Lock and key” and “What it cost” were left as they are.');
    await expect(page.getByLabel('Words')).toHaveValue('Mind the step.');
    await expect(holder).toHaveValue('Grace H.');
    expect(heard).toEqual([]);
});

test('a box stands on the form beside a list, and is empty again for the next record', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await page.goto(`/admin/shelves?s=${run}`);
    const name = `${run} iron`;
    const form = page.locator('.col-left form');
    await form.getByLabel('Name').fill(name);
    await box(page).getByLabel('Opens with').selectOption('A key');
    await box(page).getByLabel('Who has it').fill('Linus');
    // As wide as the form's own fields, and no wider than the form.
    const [own, of, all] = await Promise.all(
        [form.getByLabel('Name'), box(page).getByLabel('Who has it'), form].map((one) => one.boundingBox()),
    );
    expect(Math.abs(own!.width - of!.width)).toBeLessThan(2);
    expect(of!.x + of!.width).toBeLessThanOrEqual(all!.x + all!.width + 1);
    await form.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(row(page, name)).toContainText('Linus');
    await expect(box(page).getByLabel('Opens with')).toHaveValue('none');
    await expect(form.getByLabel('Name')).toHaveValue('');

    // One that nobody touched is kept as it stood.
    await form.getByLabel('Name').fill(`${run} tin`);
    await form.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(row(page, `${run} tin`)).toBeVisible();
    await expect(row(page, `${run} tin`)).not.toContainText('At the desk');
    expect(heard).toEqual([]);
});

test('on a screen laid out like a post, a box stands below the text or at the side, under its own heading', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await page.goto('/admin/notes/new');
    const title = `Harbour ${run}`;
    await page.getByLabel('Title').fill(title);
    const heading = (name: string) => page.locator('.postbox').getByRole('heading', { name, exact: true });
    const place = async (name: string) => (await heading(name).boundingBox())!;
    await expect(heading('Sources')).toBeVisible();
    const [below, side, publish] = [await place('Sources'), await place('Reminder'), await place('Publish')];
    expect(side.x).toBeGreaterThan(below.x + below.width);
    expect(Math.abs(side.x - publish.x)).toBeLessThan(2);
    expect(side.y).toBeGreaterThan(publish.y);
    const reminder = page.getByRole('group', { name: 'Reminder' });
    const sources = page.getByRole('group', { name: 'Sources' });
    // Nothing of a box at the side reaches out of it.
    const [field, column] = [
        (await reminder.getByLabel('Remind me on').boundingBox())!,
        (await page.locator('#postbox-container-1').boundingBox())!,
    ];
    expect(field.x + field.width).toBeLessThanOrEqual(column.x + column.width);
    await reminder.getByLabel('Remind me on').fill('2027-03-01T09:30');
    await sources.getByLabel('Links').fill('https://example.test/a\nhttps://example.test/b');
    await editorStands(page);
    await sources.getByLabel('Grace').check();
    // A number is typed into a text with a number pad, as narrow as WordPress's, and is judged by the server.
    const pages = sources.getByLabel('Pages read');
    await expect(pages).toHaveAttribute('type', 'text');
    await expect(pages).toHaveAttribute('inputmode', 'numeric');
    expect((await pages.boundingBox())!.width).toBeLessThan(100);
    await pages.fill('1,200');
    await page.getByRole('button', { name: 'Save Draft' }).click();
    await expect(sources.getByRole('alert').filter({ hasText: /./ })).toHaveText(
        'Enter a whole number for Pages read, in the digits 0 to 9.',
    );
    await expect(pages).toHaveValue('1,200');
    await pages.fill('1200');
    await page.getByRole('button', { name: 'Save Draft' }).click();
    await expect(page.locator('.notice-success')).toContainText('Note added.');
    await page.goto('/admin/notes');
    await expect(row(page, title).locator('td[data-colname="Sources"]')).toHaveText('2');
    await page.getByRole('link', { name: `Edit ${title}`, exact: true }).click();
    await expect(reminder.getByLabel('Remind me on')).toHaveValue('2027-03-01T09:30');
    await expect(sources.getByLabel('Links')).toHaveValue('https://example.test/a\nhttps://example.test/b');
    await expect(sources.getByLabel('Grace')).toBeChecked();
    await expect(sources.getByLabel('Ada')).not.toBeChecked();
    await expect(pages).toHaveValue('1200');
    expect(heard).toEqual([]);

    // On a phone the side stands under the text, and the page is as wide as the screen.
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(reminder).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});

test('without its file, a box is missing and the form is not', async ({ page }) => {
    await page.route('**/vendor/admin/box.js*', (route) => route.abort());
    await signIn(page);
    await page.goto('/admin/signs/new');
    const room = `Loft ${run}`;
    await page.getByRole('textbox', { name: 'Room' }).fill(room);
    await page.getByLabel('Words').fill('Mind your head.');
    await editorStands(page);
    await expect(box(page)).toHaveCount(0);
    await page.getByRole('button', { name: 'Add Sign' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign added.');
    await page.goto('/admin/signs');
    await expect(row(page, room)).toBeVisible();
});
