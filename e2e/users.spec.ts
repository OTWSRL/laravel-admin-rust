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
    // Signing in was typing the password, so the form doesn't ask for it again so soon.
    await expect(page.locator('#field-current_password')).toHaveCount(0);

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

    await password.fill(THEIRS);
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.locator('#field-email-error')).toHaveText('A user with this email address already exists.');
    await expect(page.locator('#field-password-error')).toHaveCount(0);

    await page.getByLabel('Email').fill('Zed@Example.test');
    await password.fill(THEIRS);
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
    await expect(password).toHaveValue('');
    await expect(password).toHaveAttribute('autocomplete', 'new-password');
    // Nobody gave them a capability beside their role's, so the form doesn't speak of any.
    await expect(page.locator('#field-role')).toBeVisible();
    await expect(page.locator('#field-direct_grants')).toHaveCount(0);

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

    const saved = page.waitForResponse((response) => response.request().method() === 'PUT');
    await password.fill(`${THEIRS}-changed`);
    await page.getByRole('button', { name: 'Update User' }).click();
    await saved;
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

/** Finds who is called `name` and leads to the page that asks once more before they are deleted. */
async function chooseToDelete(page: Page, search: string, name: string) {
    await page.getByRole('searchbox', { name: 'Search Users' }).fill(search);
    await page.getByRole('button', { name: 'Search Users' }).click();
    // The list the search brings is a new page, and a tick or a choice made before it lands is lost with the old one.
    await expect(page).toHaveURL(`/admin/users?s=${search}`);
    await page.getByRole('checkbox', { name: `Select ${name}` }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('heading', { name: 'Delete Users', level: 1 })).toBeVisible();
}

test('a user is deleted on a page that asks once more, and never the one deleting', async ({ page }) => {
    await openUsers(page);
    // No browser's own question comes before it.
    const asked: string[] = [];
    page.on('dialog', (dialog) => {
        asked.push(dialog.message());
        void dialog.dismiss();
    });
    // One's own row has no box and no action, and the page itself says no to whoever knows its address.
    await page.goto('/admin/users?s=example.test');
    const own = page.locator('.wp-list-table tbody tr', { hasText: 'Ada Admin' });
    await expect(own).toHaveCount(1);
    await expect(own.getByRole('checkbox')).toHaveCount(0);
    await expect(own.getByRole('button', { name: 'Delete', includeHidden: true })).toHaveCount(0);
    const edit = await own.getByRole('link', { name: 'Edit Ada Admin' }).getAttribute('href');
    await page.goto(`/admin/users/delete?ids=${/users\/(\d+)\/edit/.exec(edit!)![1]}`);
    await expect(page.locator('#wpbody-content')).toContainText("You can't delete your own account.");
    await expect(page.getByRole('button', { name: 'Confirm Deletion' })).toHaveCount(0);

    await page.locator('#adminmenu').getByRole('link', { name: 'Users' }).click();
    await chooseToDelete(page, 'zed', 'Zed Zulu II');
    await expect(page).toHaveURL(/\/admin\/users\/delete\?ids=\d+$/);
    await expect(page.locator('#wpbody-content')).toContainText('You have chosen this user for deletion:');
    await expect(page.locator('#wpbody-content')).toContainText('zed@example.test');
    await page.getByRole('button', { name: 'Confirm Deletion' }).click();
    await expect(page).toHaveURL('/admin/users');
    await expect(page.getByRole('status')).toHaveText('1 user deleted.');
    await page.goto('/admin/users?s=zed');
    await expect(page.locator('.wp-list-table tbody')).toHaveText('No users found.');
    expect(asked).toEqual([]);
});

test('what somebody has is given to somebody else when they are deleted', async ({ page, browser }) => {
    // A name no other test, and no other engine's run of the same test, gave.
    const name = `Pat ${Date.now()}`;
    const email = `pat-${Date.now()}@example.test`;
    await openUsers(page);
    await page.goto('/admin/users/new');
    await page.getByLabel('Name').fill(name);
    await page.getByLabel('Email').fill(email);
    await page.locator('#field-role').selectOption('administrator');
    await page.locator('#field-password').fill(THEIRS);
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.getByRole('status')).toHaveText('User added.');

    // They print two pages.
    const theirs = await browser.newContext();
    const pat = await theirs.newPage();
    await signIn(pat, email, THEIRS);
    await expect(pat).toHaveURL('/admin');
    await pat.goto('/admin/printers/new');
    await pat.getByLabel('Name').fill(`Printer of ${name}`);
    await pat.getByLabel('Your password').fill(THEIRS);
    await pat.getByRole('button', { name: 'Add Printer' }).click();
    await expect(pat).toHaveURL('/admin/printers');
    await pat.goto('/admin/printers?paged=99');
    await pat.getByRole('link', { name: `Edit Printer of ${name}` }).click();
    for (let printed = 0; printed < 2; printed += 1) {
        const answer = pat.waitForResponse((response) => response.request().method() === 'POST');
        await pat.getByRole('button', { name: 'Print', exact: true }).click();
        expect((await answer).ok()).toBe(true);
    }
    await theirs.close();

    const content = page.locator('#wpbody-content');
    const under = async (search: string, whose: string) => {
        await page.goto(`/admin/users?s=${search}`);
        const row = page.locator('.wp-list-table tbody tr', { hasText: whose });
        await row.hover();
        await row.getByRole('button', { name: 'Delete' }).click();
        await expect(content).toContainText(whose);
    };
    await under('pat-', name);
    await expect(content).toContainText('Content owned by this user');
    await expect(content).toContainText('2 print jobs');
    const to = page.getByLabel('Give it to');
    await expect(to).toHaveValue('');
    // It is chosen what becomes of it, and nobody is deleted before.
    await page.getByRole('button', { name: 'Confirm Deletion' }).click();
    await expect(content.getByRole('alert')).toHaveText('Choose who gets it, or “Nobody: leave it as it is”.');
    await to.selectOption({ label: 'Bob Reader (reader@example.test)' });
    await page.getByRole('button', { name: 'Confirm Deletion' }).click();
    await expect(page).toHaveURL('/admin/users');
    await expect(page.getByRole('status')).toHaveText('1 user deleted. 2 items were given to Bob Reader.');
    // They are his now.
    await under('reader', 'Bob Reader');
    await expect(content).toContainText('2 print jobs');
});
