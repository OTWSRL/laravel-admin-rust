import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** A name no earlier run of these tests left behind: the shelves are kept while the server runs. */
const run = Date.now().toString(36);

/** The names on the list, in its order. */
const names = (page: Page) => page.locator('.wp-list-table .row-title');

test('a record is added beside the list, which stays as it is shown, and the form is empty for the next', async ({ page }) => {
    const failed: string[] = [];
    page.on('pageerror', (error) => failed.push(error.message));
    await signIn(page);
    await page.goto(`/admin/shelves?s=${run}`);

    const form = page.locator('.col-left form');
    await expect(form.getByRole('heading', { name: 'Add Shelf', level: 2 })).toBeVisible();
    // The form is here: no button leads to another.
    await expect(page.getByRole('link', { name: 'Add Shelf' })).toHaveCount(0);
    for (const [name, room] of [[`${run} oak`, 'The attic'], [`${run} ash`, '—']] as const) {
        await form.getByLabel('Name').fill(name);
        await form.getByLabel('Room').selectOption({ label: room });
        await form.getByLabel('Note').fill(`About ${name}`);
        await form.getByRole('button', { name: 'Add Shelf' }).click();
        await expect(page.getByText('Shelf added.')).toBeVisible();
        await expect(names(page).filter({ hasText: name })).toBeVisible();
        await expect(form.getByLabel('Name')).toHaveValue('');
        await expect(form.getByLabel('Room')).toHaveValue('');
        await expect(form.getByLabel('Note')).toHaveValue('');
        // The search it was added under is still the one in the address and in its box.
        await expect(page).toHaveURL(new RegExp(`/admin/shelves\\?s=${run}$`));
        await expect(page.getByLabel('Search Shelves')).toHaveValue(run);
    }
    await expect(names(page)).toHaveText([`${run} ash`, `${run} oak`]);
    expect(failed).toEqual([]);
});

test('what is refused is said at its field, and what was typed stays', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/shelves');
    const form = page.locator('.col-left form');
    const add = form.getByRole('button', { name: 'Add Shelf' });
    // The box another package has on the form keeps an empty place for what is wrong at each of its fields.
    const wrong = form.getByRole('alert').filter({ hasText: /\S/ });
    await add.click();
    await expect(wrong).toHaveText('Name is required.');
    await expect(form.getByLabel('Name')).toHaveAttribute('aria-invalid', 'true');

    await form.getByLabel('Name').fill(`${run} elm`);
    await add.click();
    await expect(page.getByText('Shelf added.')).toBeVisible();
    await expect(wrong).toHaveCount(0);
    await form.getByLabel('Name').fill(`${run} elm`);
    await form.getByLabel('Note').fill('Twice');
    await add.click();
    await expect(wrong).toHaveText('There is a shelf with that name already.');
    await expect(form.getByLabel('Name')).toHaveValue(`${run} elm`);
    await expect(form.getByLabel('Note')).toHaveValue('Twice');
    // The list's own controls are beside it and work as ever.
    page.on('dialog', (dialog) => dialog.accept());
    await names(page).filter({ hasText: `${run} elm` }).hover();
    await page.locator('.wp-list-table tbody tr', { hasText: `${run} elm` }).getByRole('button', { name: 'Delete' }).click();
    await expect(page.getByText('The shelves were deleted.')).toBeVisible();
    await expect(form.getByLabel('Note')).toHaveValue('Twice');
});

test('an action with a page of its own opens it with what was ticked, and asks nothing before', async ({ page }) => {
    await signIn(page);
    await page.goto(`/admin/shelves?s=${run}`);
    const form = page.locator('.col-left form');
    for (const name of [`${run} fir`, `${run} yew`]) {
        await form.getByLabel('Name').fill(name);
        await form.getByLabel('Room').selectOption({ label: 'The hall' });
        await form.getByRole('button', { name: 'Add Shelf' }).click();
        await expect(names(page).filter({ hasText: name })).toBeVisible();
    }
    page.on('dialog', (dialog) => {
        throw new Error(`it asked: ${dialog.message()}`);
    });
    const row = (name: string) => page.locator('.wp-list-table tbody tr', { hasText: `${run} ${name}` });

    // Of the ticked ones, from the list above the table.
    await row('fir').getByRole('checkbox').check();
    await row('yew').getByRole('checkbox').check();
    await page.getByLabel('Select bulk action').selectOption('Move');
    await page.getByRole('button', { name: 'Apply' }).first().click();
    await expect(page).toHaveURL(/\/admin\/move-shelves\?ids=\d+(,|%2C)\d+$/);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Move Shelves');
    const content = page.locator('#wpbody-content');
    await expect(content).toContainText(`${run} fir`);
    await expect(content).toContainText(`${run} yew`);
    await page.getByRole('button', { name: 'Move', exact: true }).click();
    await expect(page.getByText('Choose a room.')).toBeVisible();
    await page.getByLabel('Move to').selectOption({ label: 'The attic' });
    await page.getByRole('button', { name: 'Move', exact: true }).click();
    await expect(page.getByRole('status')).toHaveText('2 shelves were moved to the attic.');

    // And of one, under its row.
    await page.goto(`/admin/shelves?s=${run}`);
    await expect(row('fir')).toContainText('The attic');
    await expect(row('yew')).toContainText('The attic');
    await row('yew').hover();
    await row('yew').getByRole('button', { name: 'Move' }).click();
    await expect(page).toHaveURL(/\/admin\/move-shelves\?ids=\d+$/);
    await expect(content).not.toContainText(`${run} fir`);

    // Opened from the menu it has nothing to move, and says where that is chosen.
    await page.goto('/admin/move-shelves');
    await expect(content).toContainText('Tick the shelves to move in their list');
});

test('the form is at the left of the list, and above it on a phone', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/shelves');
    const place = async () => {
        const [form, table] = [page.locator('.col-left'), page.locator('.col-right')];
        const [one, other] = [await form.boundingBox(), await table.boundingBox()];
        if (!one || !other) throw new Error('both stand on the page');
        return { one, other };
    };
    const wide = await place();
    expect(wide.one.x + wide.one.width).toBeLessThanOrEqual(wide.other.x);
    expect(wide.other.width).toBeGreaterThan(wide.one.width);
    expect(Math.abs(wide.one.y - wide.other.y)).toBeLessThan(2);

    await page.setViewportSize({ width: 390, height: 844 });
    const narrow = await place();
    expect(narrow.one.y + narrow.one.height).toBeLessThanOrEqual(narrow.other.y);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});

test('a list that opens sorted by a column says so, and the first click turns it round', async ({ page }) => {
    await signIn(page);
    await page.goto(`/admin/shelves?s=turned-${run}`);
    const form = page.locator('.col-left form');
    for (const name of ['b', 'a', 'c']) {
        await form.getByLabel('Name').fill(`turned-${run}-${name}`);
        await form.getByRole('button', { name: 'Add Shelf' }).click();
        await expect(names(page).filter({ hasText: `turned-${run}-${name}` })).toBeVisible();
        await expect(form.getByLabel('Name')).toHaveValue('');
    }
    const head = page.getByRole('columnheader', { name: 'Name' });
    const inOrder = (...of: string[]) => of.map((name) => `turned-${run}-${name}`);
    await expect(names(page)).toHaveText(inOrder('a', 'b', 'c'));
    await expect(head).toHaveAttribute('aria-sort', 'ascending');
    // The arrow that says so is the dark one.
    await expect(head.locator('.sorting-indicator.asc')).toHaveCSS('opacity', '1');
    await expect(head.locator('.sorting-indicator.desc')).toHaveCSS('opacity', '0.35');

    await head.getByRole('link').focus();
    await page.keyboard.press('Enter');
    await expect(page).toHaveURL(`/admin/shelves?s=turned-${run}&orderby=name&order=desc`);
    await expect(names(page)).toHaveText(inOrder('c', 'b', 'a'));
    await expect(head).toHaveAttribute('aria-sort', 'descending');

    await head.getByRole('link').click();
    await expect(page).toHaveURL(`/admin/shelves?s=turned-${run}&orderby=name&order=asc`);
    await expect(names(page)).toHaveText(inOrder('a', 'b', 'c'));
});
