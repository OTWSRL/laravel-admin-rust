import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function openAccounts(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await page.locator('#adminmenu').getByRole('link', { name: 'Accounts' }).click();
    await expect(page.getByRole('heading', { name: 'Accounts', level: 1 })).toBeVisible();
}

/** The names in the list's first column, top to bottom. */
function names(page: Page) {
    return page.locator('.wp-list-table tbody td.column-name strong');
}

/** Marks the document, to tell an Inertia visit from a full page load. */
async function mark(page: Page) {
    await page.evaluate(() => {
        (window as unknown as { mark: string }).mark = 'kept';
    });
}

async function marked(page: Page) {
    return page.evaluate(() => (window as unknown as { mark?: string }).mark === 'kept');
}

test('a list is paged, sorted and searched without reloading the page', async ({ page }) => {
    await openAccounts(page);
    await expect(page).toHaveURL('/admin/accounts');
    await expect(page).toHaveTitle('Accounts · OTW Admin');
    await expect(page.locator('#adminmenu').getByRole('link', { name: 'Accounts' })).toHaveAttribute('aria-current', 'page');
    await expect(names(page)).toHaveText(['Ada Admin', 'Bob Reader', 'Cara Cole']);
    await expect(page.locator('.displaying-num').first()).toHaveText('8 accounts');
    await expect(page.locator('.paging-input').first()).toHaveText('1 of 3');
    // The stylesheet's list table: rows are striped, and the name stands out.
    await expect(page.locator('.wp-list-table')).toHaveClass(/striped/);
    await mark(page);

    await page.getByRole('link', { name: 'Next page' }).first().click();
    await expect(page).toHaveURL('/admin/accounts?paged=2');
    await expect(names(page)).toHaveText(['Dev Das', 'Eli Evans', 'Fay Fox']);

    await page.getByRole('link', { name: 'Last page' }).first().click();
    await expect(names(page)).toHaveText(['Gus Gray', 'Hana Hill']);
    await expect(page.getByRole('link', { name: 'Next page' })).toHaveCount(0);

    // Sorting starts again at the first page; a second click turns the order around.
    await page.getByRole('columnheader', { name: 'Name' }).getByRole('link').click();
    await expect(page).toHaveURL('/admin/accounts?orderby=name&order=asc');
    await expect(page.getByRole('columnheader', { name: 'Name' })).toHaveAttribute('aria-sort', 'ascending');
    await page.getByRole('columnheader', { name: 'Name' }).getByRole('link').click();
    await expect(page).toHaveURL('/admin/accounts?orderby=name&order=desc');
    await expect(names(page)).toHaveText(['Hana Hill', 'Gus Gray', 'Fay Fox']);
    await expect(page.getByRole('columnheader', { name: 'Role' }).getByRole('link')).toHaveCount(0);

    // Searching keeps the sort.
    await page.getByRole('searchbox', { name: 'Search Accounts' }).fill('  ra  ');
    await page.getByRole('button', { name: 'Search Accounts' }).click();
    await expect(page).toHaveURL('/admin/accounts?s=ra&orderby=name&order=desc');
    await expect(names(page)).toHaveText(['Gus Gray', 'Cara Cole']);
    await expect(page.locator('.subtitle')).toHaveText('Search results for: ra');
    await expect(page.locator('.displaying-num').first()).toHaveText('2 accounts');

    await page.getByRole('searchbox', { name: 'Search Accounts' }).fill('nobody-by-this-name');
    await page.getByRole('searchbox', { name: 'Search Accounts' }).press('Enter');
    await expect(page.locator('.wp-list-table tbody')).toHaveText('No accounts found.');
    await expect(page.locator('.displaying-num').first()).toHaveText('0 accounts');

    expect(await marked(page)).toBe(true);

    // The address alone brings the same list back.
    await page.goto('/admin/accounts?s=ra&orderby=name&order=desc');
    await expect(names(page)).toHaveText(['Gus Gray', 'Cara Cole']);
    await expect(page.getByRole('searchbox', { name: 'Search Accounts' })).toHaveValue('ra');
});

test('the search box shows what was typed as text', async ({ page }) => {
    await openAccounts(page);

    await page.getByRole('searchbox', { name: 'Search Accounts' }).fill('<img src=x onerror=window.pwned=1>');
    await page.getByRole('button', { name: 'Search Accounts' }).click();

    await expect(page.locator('.subtitle strong')).toHaveText('<img src=x onerror=window.pwned=1>');
    expect(await page.evaluate(() => 'pwned' in window)).toBe(false);
});

test('a bulk action asks first, runs on the ticked rows, and says what happened', async ({ page }) => {
    await openAccounts(page);
    await page.getByRole('link', { name: 'Last page' }).first().click();
    await expect(names(page)).toHaveText(['Gus Gray', 'Hana Hill']);
    await mark(page);

    // Nothing chosen: the admin says so and changes nothing.
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('alert')).toHaveText('Choose an action first.');

    await page.getByRole('checkbox', { name: 'Select Gus Gray' }).check();
    await page.getByRole('checkbox', { name: 'Select Hana Hill' }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');

    // The question is asked, and declining it sends nothing.
    const questions: string[] = [];
    const sent: string[] = [];
    page.on('request', (request) => {
        if (request.method() === 'POST') sent.push(request.url());
    });
    page.once('dialog', (dialog) => {
        questions.push(dialog.message());
        void dialog.dismiss();
    });
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect.poll(() => questions).toEqual(['Delete the selected accounts?']);
    expect(sent).toEqual([]);
    await expect(names(page)).toHaveText(['Gus Gray', 'Hana Hill']);

    page.once('dialog', (dialog) => {
        questions.push(dialog.message());
        void dialog.accept();
    });
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect.poll(() => questions.length).toBe(2);

    // The last page is gone with its rows, so the list shows the new last page.
    await expect(page.getByRole('status')).toHaveText('2 accounts deleted.');
    await expect(page).toHaveURL('/admin/accounts?paged=2');
    await expect(names(page)).toHaveText(['Dev Das', 'Eli Evans', 'Fay Fox']);
    await expect(page.locator('.displaying-num').first()).toHaveText('6 accounts');
    expect(await marked(page)).toBe(true);

    // The notice is shown once.
    await page.getByRole('link', { name: 'First page' }).first().click();
    await expect(names(page)).toHaveText(['Ada Admin', 'Bob Reader', 'Cara Cole']);
    await expect(page.getByRole('status')).toHaveCount(0);

    // Select all ticks every row; the resource keeps the account doing the deleting.
    await page.getByRole('checkbox', { name: 'Select all' }).check();
    await expect(page.getByRole('checkbox', { name: 'Select Cara Cole' })).toBeChecked();
    await page.getByRole('checkbox', { name: 'Select Bob Reader' }).uncheck();
    await page.getByRole('checkbox', { name: 'Select Cara Cole' }).uncheck();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('alert')).toHaveText("You can't delete your own account.");
    await expect(names(page)).toHaveText(['Ada Admin', 'Bob Reader', 'Cara Cole']);
});

test('the Users screen lists, searches and sorts the application\'s users', async ({ page }) => {
    await openAccounts(page);
    await page.locator('#adminmenu').getByRole('link', { name: 'Users' }).click();

    await expect(page).toHaveURL('/admin/users');
    await expect(page.getByRole('heading', { name: 'Users', level: 1 })).toBeVisible();
    await expect(page.locator('#adminmenu').getByRole('link', { name: 'Users' })).toHaveAttribute('aria-current', 'page');
    await expect(names(page).first()).toHaveText('Ada Admin');
    await expect(page.locator('.wp-list-table tbody tr').first().locator('td.column-email')).toHaveText('admin@example.test');
    await page.getByRole('columnheader', { name: 'Email' }).getByRole('link').click();
    await expect(page).toHaveURL('/admin/users?orderby=email&order=asc');
    await expect(names(page).first()).toHaveText('Ada Admin');
    await page.getByRole('searchbox', { name: 'Search Users' }).fill('reader');
    await page.getByRole('button', { name: 'Search Users' }).click();
    await expect(names(page)).toHaveText(['Bob Reader']);
    await expect(page.locator('.displaying-num').first()).toHaveText('1 user');
});

test('an admin page that does not exist says so inside the frame', async ({ page }) => {
    await openAccounts(page);

    await page.goto('/admin/nothing-here');

    await expect(page.getByRole('heading', { name: "This admin page doesn't exist." })).toBeVisible();
    await expect(page.locator('#adminmenu')).toBeVisible();
});

test('a page that was asked for too often says to try again', async ({ page }) => {
    await openAccounts(page);
    await page.route('/admin/nothing-here', async (route) => {
        const answer = await route.fetch();
        const body = (await answer.text()).replace('"status":404', '"status":429');
        await route.fulfill({ response: answer, status: 429, body });
    });

    await page.goto('/admin/nothing-here');

    await expect(page.getByRole('heading', { name: 'Too much was asked at once. Try again in a moment.' })).toBeVisible();
    await expect(page.getByText('If you were saving or deleting something, nothing of it was changed.')).toBeVisible();
});
