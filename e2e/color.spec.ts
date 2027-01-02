// A field for a colour: a box to type it in, and the browser's own picker beside it. On a settings screen ("Letterhead"), on a form
// ("Shelves"), and in a box that another package has on a form ("Lock and key"). The window that a picker opens is the browser's own
// and out of a test's reach: here a picker is given its value as that window gives it.

import { expect, test, type Locator, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { save } from './saves';
import { editorStands } from './still';

/** Names no other engine's run left behind: what is saved is kept while the server runs. */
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

/** The box a colour is typed in, and the picker beside it. */
const color = (on: Page | Locator, label: string) => ({
    box: on.getByRole('textbox', { name: label, exact: true }),
    picker: on.getByLabel(`Pick ${label}`, { exact: true }),
});

/** Both show this colour. */
async function show({ box, picker }: ReturnType<typeof color>, value: string) {
    await expect(box).toHaveValue(value);
    await expect(picker).toHaveValue(value);
    await expect(picker).not.toHaveClass(/is-none/);
}

/** What the picker looks like: the strip a struck-through one has is drawn by its style alone. */
const struck = (picker: Locator) => picker.evaluate((input) => getComputedStyle(input).backgroundImage.includes('gradient'));

/** One field for a colour, on whichever form it stands: what is typed and what is picked follow each other. */
async function followEachOther({ box, picker }: ReturnType<typeof color>) {
    const both = { box, picker };
    await box.fill('#AA3344');
    await expect(picker).toHaveValue('#aa3344');
    await expect(picker).not.toHaveClass(/is-none/);
    expect(await struck(picker)).toBe(false);
    await picker.fill('#225577');
    await show(both, '#225577');

    // What is no colour shows none, and is still what was typed.
    for (const typed of ['#22557', 'red', '#2255777', '']) {
        await box.fill(typed);
        await expect(picker).toHaveClass(/is-none/);
        await expect(box).toHaveValue(typed);
        expect(await struck(picker)).toBe(true);
    }
    // Any colour can be picked where there was none, black as well.
    await picker.fill('#000000');
    await show(both, '#000000');
}

/** A field with something wrong in it says its name, what is wrong and what it is for to whoever listens. */
async function isWrong({ box }: ReturnType<typeof color>, says: string, help: string) {
    await expect(box).toHaveAttribute('aria-invalid', 'true');
    await expect(box).toHaveAccessibleDescription(`${says} ${help}`);
}

test('a colour on a settings screen is typed or picked, is saved in one spelling, and can be left out', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await page.goto('/admin/settings/letterhead');
    const ink = color(page, 'Ink');
    await expect(ink.box).toBeVisible();
    await expect(ink.box).toHaveAccessibleDescription('What the name is printed in. Leave it empty for black.');
    await followEachOther(ink);

    await ink.box.fill('#ABCDEF');
    await save(page, 'Save Changes');
    await expect(page.locator('.notice-success')).toHaveText('Settings saved.');
    await page.reload();
    await show(ink, '#abcdef');

    await ink.box.fill('');
    await save(page, 'Save Changes');
    await page.reload();
    await expect(ink.box).toHaveValue('');
    await expect(ink.picker).toHaveClass(/is-none/);
    expect(heard).toEqual([]);
});

test('what is no colour is said at its field, and the keyboard alone does for all of it', async ({ page, browserName }) => {
    await signIn(page);
    await page.goto('/admin/settings/letterhead');
    const ink = color(page, 'Ink');
    await ink.box.focus();
    await page.keyboard.press('ControlOrMeta+a');
    await page.keyboard.type('blue');
    await page.keyboard.press('Enter');
    await expect(page.getByText('Enter a color for Ink, such as #2271b1.')).toBeVisible();
    await expect(ink.box).toHaveValue('blue');
    await isWrong(ink, 'Enter a color for Ink, such as #2271b1.', 'What the name is printed in. Leave it empty for black.');

    await ink.box.focus();
    // In Safari no key leads to a picker for colours, on any page. The box takes all that one could give.
    if (browserName !== 'webkit') {
        await page.keyboard.press('Tab');
        await expect(ink.picker).toBeFocused();
        await page.keyboard.press('Shift+Tab');
        await expect(ink.box).toBeFocused();
    }
    await page.keyboard.press('ControlOrMeta+a');
    await page.keyboard.type('#0000FF');
    await page.keyboard.press('Enter');
    await expect(page.locator('.notice-success')).toHaveText('Settings saved.');
    await show(ink, '#0000ff');
});

test('a colour on a form beside a list and on the form of its own', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await page.goto(`/admin/shelves?s=${run}`);
    const form = page.locator('.col-left form');
    const paint = color(form, 'Paint');
    await expect(paint.picker).toHaveClass(/is-none/);
    await followEachOther(paint);
    await form.getByLabel('Name').fill(`${run} red`);
    await paint.box.fill('red');
    await save(page, 'Add Shelf');
    await isWrong(paint, 'Enter a color for Paint, such as #2271b1.', 'Leave it empty for bare wood.');
    await expect(paint.box).toHaveValue('red');
    await paint.picker.fill('#aa0000');
    await save(page, 'Add Shelf');
    await expect(page.getByText('Shelf added.')).toBeVisible();
    // Empty again for the next.
    await expect(paint.box).toHaveValue('');
    await expect(paint.picker).toHaveClass(/is-none/);

    await page.getByRole('link', { name: `Edit ${run} red`, exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Edit Shelf', level: 1 })).toBeVisible();
    const own = color(page, 'Paint');
    await show(own, '#aa0000');
    await own.box.fill('#00AA00');
    await save(page, 'Update Shelf');
    await expect(page.locator('.notice-success')).toContainText('Shelf updated.');
    await page.reload();
    await show(own, '#00aa00');
    expect(heard).toEqual([]);
});

test('a colour in a box of another package shows for a choice, and is saved with the form', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await page.goto('/admin/signs/new');
    const room = `Pantry ${run}`;
    await page.getByRole('textbox', { name: 'Room' }).fill(room);
    await page.getByLabel('Words').fill('Do not feed the cook.');
    const box = page.getByRole('group', { name: 'Lock and key' });
    const tag = color(box, 'Its tag');
    await expect(box.getByLabel('Opens with')).toBeVisible();
    await expect(tag.box).toBeHidden();
    await expect(tag.picker).toBeHidden();
    await box.getByLabel('Opens with').selectOption('A key');
    await followEachOther(tag);

    await tag.box.fill('#12345');
    await editorStands(page);
    await save(page, 'Add Sign');
    await expect(box.getByRole('alert').filter({ visible: true })).toHaveText('Enter a color for Its tag, such as #2271b1.');
    await expect(tag.box).toHaveAttribute('aria-invalid', 'true');
    await tag.picker.fill('#123456');
    await editorStands(page);
    await save(page, 'Add Sign');
    await expect(page.locator('.notice-success')).toContainText('Sign added.');
    await page.goto('/admin/signs');
    await page.getByRole('link', { name: `Edit ${room}`, exact: true }).click();
    await show(tag, '#123456');
    expect(heard).toEqual([]);
});
