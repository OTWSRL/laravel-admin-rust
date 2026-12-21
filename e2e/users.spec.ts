import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page, email: string, password: string) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(password);
    await page.getByRole('button', { name: 'Log In' }).click();
}

async function openUsers(page: Page) {
    await signIn(page, 'admin@example.test', PASSWORD);
    await page.locator('#adminmenu').getByRole('link', { name: 'Users' }).click();
    await expect(page.getByRole('heading', { name: 'Users', level: 1 })).toBeVisible();
}

/** The password of the user these tests add. It exists only in the throwaway database. */
const THEIRS = 'zed-only-password-1';

test('a user is added, with problems shown beside their fields', async ({ page }) => {
    await openUsers(page);
    await page.evaluate(() => {
        (window as unknown as { mark: string }).mark = 'kept';
    });

    await page.getByRole('link', { name: 'Add User' }).click();
    await expect(page).toHaveURL('/admin/users/new');
    await expect(page.getByRole('heading', { name: 'Add User', level: 1 })).toBeVisible();
    await expect(page).toHaveTitle('Add User · OTW Admin');
    await expect(page.locator('#field-role')).toHaveValue('subscriber');
    await expect(page.locator('#adminmenu').getByRole('link', { name: 'Users' })).toHaveAttribute('aria-current', 'page');

    const password = page.locator('#field-password');
    const mine = page.locator('#field-current_password');

    // An address in use, and a password that is too short.
    await page.getByLabel('Name').fill('Zed Zulu');
    await page.getByLabel('Email').fill('reader@example.test');
    await password.fill('short');
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.locator('#field-password-error')).toHaveText('Password must be at least 8 characters.');
    await expect(password).toHaveAttribute('aria-invalid', 'true');
    await expect(password).toHaveValue('');
    await expect(page.getByLabel('Name')).toHaveValue('Zed Zulu');
    await expect(page).toHaveURL('/admin/users/new');

    // Adding a user takes the administrator's own password.
    await password.fill(THEIRS);
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.locator('#field-current_password-error')).toHaveText(
        'Type your own password to add a user, or to change a password or an email address.',
    );
    await password.fill(THEIRS);
    await mine.fill(PASSWORD);
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.locator('#field-email-error')).toHaveText('A user with this email address already exists.');
    await expect(page.locator('#field-password-error')).toHaveCount(0);

    await page.getByLabel('Email').fill('Zed@Example.test');
    await password.fill(THEIRS);
    await mine.fill(PASSWORD);
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page).toHaveURL('/admin/users');
    await expect(page.getByRole('status')).toHaveText('User added.');
    expect(await page.evaluate(() => (window as unknown as { mark?: string }).mark)).toBe('kept');

    await page.getByRole('searchbox', { name: 'Search Users' }).fill('zed');
    await page.getByRole('button', { name: 'Search Users' }).click();
    await expect(page.locator('.wp-list-table tbody td.column-email')).toHaveText(['zed@example.test']);
});

test('a user is edited, and a new password is the one that signs in', async ({ page, browser }) => {
    await openUsers(page);

    await page.getByRole('link', { name: 'Edit Zed Zulu' }).click();
    await expect(page.getByRole('heading', { name: 'Edit User', level: 1 })).toBeVisible();
    await expect(page.getByLabel('Name')).toHaveValue('Zed Zulu');
    await expect(page.getByLabel('Email')).toHaveValue('zed@example.test');
    const password = page.locator('#field-password');
    const mine = page.locator('#field-current_password');
    await expect(password).toHaveValue('');
    await expect(password).toHaveAttribute('autocomplete', 'new-password');
    await expect(page.locator('#field-direct_grants')).toHaveValue('None');
    await expect(page.locator('#field-direct_grants')).toBeDisabled();

    // A name changes without the administrator's password. A password doesn't.
    await page.getByLabel('Name').fill('Zed Zulu II');
    await page.getByRole('button', { name: 'Update User' }).click();
    await expect(page.getByRole('status')).toHaveText('User updated.');
    await expect(page.getByLabel('Name')).toHaveValue('Zed Zulu II');

    // The password set when adding still signs in: the edit left it alone.
    const theirs = await browser.newContext();
    const visitor = await theirs.newPage();
    await signIn(visitor, 'zed@example.test', THEIRS);
    // A new user starts as a subscriber: they may enter, and see nothing of the users.
    await expect(visitor.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await expect(visitor.locator('#adminmenu').getByRole('link', { name: 'Users' })).toHaveCount(0);

    await password.fill(`${THEIRS}-changed`);
    await page.getByRole('button', { name: 'Update User' }).click();
    await expect(page.locator('#field-current_password-error')).toHaveText(
        'Type your own password to add a user, or to change a password or an email address.',
    );
    await password.fill(`${THEIRS}-changed`);
    await mine.fill(PASSWORD);
    await page.getByRole('button', { name: 'Update User' }).click();
    await expect(page.locator('#field-current_password-error')).toHaveCount(0);
    await expect(page.getByLabel('Name')).toHaveValue('Zed Zulu II');
    await expect(password).toHaveValue('');

    // The new password ended the session that the old one opened.
    await visitor.goto('/admin');
    await expect(visitor).toHaveURL('/admin/login');
    await signIn(visitor, 'zed@example.test', THEIRS);
    await expect(visitor.getByRole('alert')).toContainText('These credentials do not match our records.');
    await signIn(visitor, 'zed@example.test', `${THEIRS}-changed`);
    await expect(visitor.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await visitor.goto('/admin/users');
    await expect(visitor.getByRole('heading', { name: 'Sorry, you are not allowed to access this page.' })).toBeVisible();
    await theirs.close();

    await page.getByRole('link', { name: 'All Users' }).click();
    await expect(page).toHaveURL('/admin/users');
});

test('text from the database is shown as text, wherever it is listed', async ({ page }) => {
    const planted = '<img src=x onerror=window.pwned=1>';
    await openUsers(page);
    await page.getByRole('link', { name: 'Add User' }).click();
    await page.getByLabel('Name').fill(planted);
    await page.getByLabel('Email').fill('planted@example.test');
    await page.locator('#field-password').fill(THEIRS);
    await page.locator('#field-current_password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.getByRole('status')).toHaveText('User added.');

    // The name is in the database now. Each list that shows it shows it as the text it is.
    for (const [screen, search] of [
        ['users', 'Search Users'],
        ['accounts', 'Search Accounts'],
    ]) {
        await page.goto(`/admin/${screen}`);
        await page.getByRole('searchbox', { name: search }).fill('planted@');
        await page.getByRole('button', { name: search }).click();
        await expect(page.locator('.wp-list-table tbody td.column-name')).toContainText([planted]);
        await expect(page.locator('.wp-list-table tbody img')).toHaveCount(0);
        expect(await page.evaluate(() => 'pwned' in window)).toBe(false);
    }
    await page.goto('/admin/users');
    await page.getByRole('searchbox', { name: 'Search Users' }).fill('planted@');
    await page.getByRole('button', { name: 'Search Users' }).click();
    const title = page.locator('.wp-list-table tbody td.column-name .row-title');
    await expect(title).toHaveText([planted]);
    await title.click();
    await expect(page.getByLabel('Name')).toHaveValue(planted);
    expect(await page.evaluate(() => 'pwned' in window)).toBe(false);
});

test('a user is deleted after a question, and never the one deleting', async ({ page }) => {
    await openUsers(page);
    await page.getByRole('searchbox', { name: 'Search Users' }).fill('example.test');
    await page.getByRole('button', { name: 'Search Users' }).click();

    await page.getByRole('checkbox', { name: 'Select Ada Admin' }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    page.once('dialog', (dialog) => {
        expect(dialog.message()).toBe("Delete the selected users? This can't be undone.");
        void dialog.accept();
    });
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('alert')).toHaveText("You can't delete your own account.");

    await page.getByRole('searchbox', { name: 'Search Users' }).fill('zed');
    await page.getByRole('button', { name: 'Search Users' }).click();
    await page.getByRole('checkbox', { name: 'Select Zed Zulu II' }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('status')).toHaveText('1 user deleted.');
    await expect(page.locator('.wp-list-table tbody')).toHaveText('No users found.');
});
