import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page, email: string) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

const menu = (page: Page) => page.locator('#adminmenu');
const roleOf = (page: Page, name: string) =>
    page.locator('.wp-list-table tbody tr', { hasText: name }).locator('td.column-role');

test('the users list shows each role and narrows to one', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await menu(page).getByRole('link', { name: 'Users' }).click();

    await expect(roleOf(page, 'Ada Admin')).toHaveText('Administrator');
    await expect(roleOf(page, 'Cara Cole')).toHaveText('Editor');
    await expect(roleOf(page, 'Bob Reader')).toHaveText('—');

    const views = page.getByRole('navigation', { name: 'Users views' });
    await expect(views.getByRole('link', { name: 'All' })).toHaveAttribute('aria-current', 'page');
    await views.getByRole('link', { name: 'Editor' }).click();
    await expect(page).toHaveURL('/admin/users?view=editor');
    await expect(page.locator('.wp-list-table tbody td.column-name .row-title')).toHaveText(['Cara Cole']);
    await expect(views.getByRole('link', { name: 'Editor' })).toHaveAttribute('aria-current', 'page');
});

test('an administrator changes a role, and never their own', async ({ page, browser }) => {
    await signIn(page, 'admin@example.test');
    await menu(page).getByRole('link', { name: 'Users' }).click();

    await page.getByRole('link', { name: 'Edit Ada Admin' }).click();
    await expect(page.getByRole('heading', { name: 'Edit User', level: 1 })).toBeVisible();
    await expect(page.locator('#field-role')).toHaveCount(0);

    await page.getByRole('link', { name: 'All Users' }).click();
    await page.getByRole('link', { name: 'Edit Dev Das' }).click();
    await expect(page.locator('#field-role')).toHaveValue('subscriber');

    // Dev is a subscriber: the admin opens for them, with nothing about users or roles in it. The example's
    // scans take a file from whoever may enter: their item stands, and leads to the one screen Dev may open.
    const theirs = await browser.newContext();
    const dev = await theirs.newPage();
    await signIn(dev, 'dev@example.test');
    await expect(menu(dev).getByRole('link')).toHaveText(['Dashboard', 'Scans']);
    await expect(menu(dev).getByRole('link', { name: 'Scans' })).toHaveAttribute('href', /\/admin\/scans\/new$/);
    await dev.goto('/admin/users');
    await expect(dev.getByRole('heading', { name: 'Sorry, you are not allowed to access this page.' })).toBeVisible();

    await page.locator('#field-role').selectOption('Administrator');
    await page.getByRole('button', { name: 'Update User' }).click();
    await expect(page.getByRole('status')).toHaveText('User updated.');
    await expect(page.locator('#field-role')).toHaveValue('administrator');

    // The new role holds on Dev's next request, in the session they already had.
    await dev.goto('/admin/users');
    await expect(dev.getByRole('heading', { name: 'Users', level: 1 })).toBeVisible();
    await expect(menu(dev).getByRole('link', { name: 'Roles' })).toBeVisible();

    // The notice of the first save is still on the page, so the save's own answer is what says this
    // one landed. Leaving the page before it would leave the save unsent.
    const saved = page.waitForResponse((response) => response.request().method() === 'PUT');
    await page.locator('#field-role').selectOption('Subscriber');
    await page.getByRole('button', { name: 'Update User' }).click();
    await saved;
    await page.getByRole('link', { name: 'All Users' }).click();
    await page.getByRole('searchbox', { name: 'Search Users' }).fill('dev das');
    await page.getByRole('button', { name: 'Search Users' }).click();
    await expect(roleOf(page, 'Dev Das')).toHaveText('Subscriber');
    await dev.goto('/admin/users');
    await expect(dev.getByRole('heading', { name: 'Sorry, you are not allowed to access this page.' })).toBeVisible();
    await theirs.close();
});

test('users and roles are for those who manage them, whatever else someone may do', async ({ page }) => {
    // Cara is an editor: she may enter, and has no part in users or roles.
    await signIn(page, 'cara@example.test');
    await expect(menu(page).getByRole('link', { name: 'Users' })).toHaveCount(0);
    await expect(menu(page).getByRole('link', { name: 'Roles' })).toHaveCount(0);
    for (const path of ['/admin/users', '/admin/users/new', '/admin/users/1/edit', '/admin/roles', '/admin/roles/new']) {
        await page.goto(path);
        await expect(
            page.getByRole('heading', { name: 'Sorry, you are not allowed to access this page.' }),
            path,
        ).toBeVisible();
    }
});

test('a role is added with its capabilities, edited and deleted', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await menu(page).getByRole('link', { name: 'Roles' }).click();
    await expect(page.getByRole('heading', { name: 'Roles', level: 1 })).toBeVisible();
    await expect(page.locator('.wp-list-table tbody td.column-name .row-title')).toHaveText([
        'Administrator',
        'Editor',
        'Author',
        'Contributor',
        'Subscriber',
    ]);

    // The administrator's role is shown, and nothing in it can be changed.
    await page.getByRole('link', { name: 'Edit Administrator' }).click();
    await expect(page.getByLabel('Name')).toBeDisabled();
    await expect(page.getByLabel('Add, edit and delete roles')).toBeChecked();
    await expect(page.getByLabel('Add, edit and delete roles')).toBeDisabled();
    await page.getByRole('link', { name: 'All Roles' }).click();

    await page.getByRole('link', { name: 'Add Role' }).click();
    // A name that could read like another role's is not a name: capitals, spaces, letters that look alike.
    await page.getByLabel('Name').fill('Editor');
    await page.getByLabel('Enter the admin').check();
    await page.getByRole('button', { name: 'Add Role' }).click();
    await expect(page.locator('#field-name-error')).toContainText("A role's name is lowercase letters, digits");

    await page.getByLabel('Name').fill('editor');
    await page.getByRole('button', { name: 'Add Role' }).click();
    await expect(page.locator('#field-name-error')).toHaveText('A role with this name already exists.');

    await page.getByLabel('Name').fill('support');
    await page.getByLabel('See the list of users').check();
    await page.getByRole('button', { name: 'Add Role' }).click();
    await expect(page.getByRole('status')).toHaveText('Role added.');
    const support = page.locator('.wp-list-table tbody tr', { hasText: 'support' });
    await expect(support.locator('td.column-capabilities')).toHaveText('2');

    await page.getByRole('link', { name: 'Edit support' }).click();
    await expect(page.getByLabel('See the list of users')).toBeChecked();
    await expect(page.getByLabel('Delete users')).not.toBeChecked();
    await page.getByLabel('See the list of users').uncheck();
    await page.getByRole('button', { name: 'Update Role' }).click();
    await expect(page.getByRole('status')).toHaveText('Role updated.');
    await expect(page.getByLabel('See the list of users')).not.toBeChecked();

    await page.getByRole('link', { name: 'All Roles' }).click();
    await page.getByRole('checkbox', { name: 'Select support' }).check();
    await page.getByRole('checkbox', { name: 'Select Subscriber' }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    page.once('dialog', (dialog) => {
        expect(dialog.message()).toBe("Delete the selected roles? This can't be undone.");
        void dialog.accept();
    });
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('status')).toHaveText("1 role deleted. Built-in roles can't be deleted.");
    await expect(page.locator('.wp-list-table tbody td.column-name .row-title')).toHaveCount(5);
});

test('holding every capability for users and roles is still not managing them', async ({ page, browser }) => {
    const capabilities = [
        'Enter the admin',
        'See the list of users',
        'Add users',
        'Edit users',
        'Delete users',
        "Change users' roles",
        'Add, edit and delete roles',
    ];
    const refused = 'Sorry, you are not allowed to access this page.';

    // Ada makes a role that holds all of them, short of what the Administrator role holds, and gives it to Fay.
    await signIn(page, 'admin@example.test');
    await menu(page).getByRole('link', { name: 'Roles' }).click();
    await page.getByRole('link', { name: 'Add Role' }).click();
    await page.getByLabel('Name').fill('helpers');
    for (const capability of capabilities) await page.getByLabel(capability, { exact: true }).check();
    await page.getByRole('button', { name: 'Add Role' }).click();
    await expect(page.getByRole('status')).toHaveText('Role added.');
    await menu(page).getByRole('link', { name: 'Users' }).click();
    await page.getByRole('link', { name: 'Edit Fay Fox' }).click();
    let saved = page.waitForResponse((response) => response.request().method() === 'PUT');
    await page.locator('#field-role').selectOption('helpers');
    await page.getByRole('button', { name: 'Update User' }).click();
    await saved;

    // Fay sees the list of users, which that capability alone opens, and nothing that changes anyone.
    const theirs = await browser.newContext();
    const fay = await theirs.newPage();
    await signIn(fay, 'fay@example.test');
    await fay.goto('/admin/users');
    await expect(fay.getByRole('heading', { name: 'Users', level: 1 })).toBeVisible();
    for (const path of ['/admin/users/new', '/admin/users/1/edit', '/admin/roles', '/admin/roles/new', '/admin/roles/1/edit']) {
        await fay.goto(path);
        await expect(fay.getByRole('heading', { name: refused }), path).toBeVisible();
    }
    await theirs.close();

    // Left as it was found: Fay with no role, and the role gone.
    saved = page.waitForResponse((response) => response.request().method() === 'PUT');
    await page.locator('#field-role').selectOption('_none');
    await page.getByRole('button', { name: 'Update User' }).click();
    await saved;
    await menu(page).getByRole('link', { name: 'Roles' }).click();
    await page.getByRole('checkbox', { name: 'Select helpers' }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('status')).toHaveText('1 role deleted.');
});

test('someone who is no longer let in can go back to nothing', async ({ page, browser, baseURL }) => {
    const refused = 'Sorry, you are not allowed to access this page.';
    const setRole = async (role: string) => {
        const saved = page.waitForResponse((response) => response.request().method() === 'PUT');
        await page.locator('#field-role').selectOption(role);
        await page.getByRole('button', { name: 'Update User' }).click();
        await saved;
    };

    // An administrator is added, signs in and looks at the lists. The password is theirs alone, and exists
    // only in the throwaway database.
    const theirPassword = 'rex-only-password-1';
    await signIn(page, 'admin@example.test');
    await menu(page).getByRole('link', { name: 'Users' }).click();
    await page.getByRole('link', { name: 'Add User' }).click();
    await page.getByLabel('Name').fill('Rex Rowe');
    await page.getByLabel('Email').fill('rex@example.test');
    await page.locator('#field-password').fill(theirPassword);
    await page.locator('#field-role').selectOption('administrator');
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.getByRole('status')).toHaveText('User added.');
    await page.getByRole('searchbox', { name: 'Search Users' }).fill('rex');
    await page.getByRole('button', { name: 'Search Users' }).click();
    await expect(page).toHaveURL('/admin/users?s=rex');
    await page.getByRole('link', { name: 'Edit Rex Rowe' }).click();
    await expect(page.locator('#field-role')).toHaveValue('administrator');

    // They use the admin over plain HTTP under a name, where the browser can't encrypt its history and
    // nothing but a new document stands between a step back and the pages that were open.
    const named = `http://admin.example.test:${new URL(baseURL ?? '').port}`;
    const theirs = await browser.newContext();
    const gus = await theirs.newPage();
    await gus.goto(`${named}/admin`);
    expect(await gus.evaluate(() => window.isSecureContext)).toBe(false);
    await gus.getByLabel('Email Address').fill('rex@example.test');
    await gus.getByLabel('Password').fill(theirPassword);
    await gus.getByRole('button', { name: 'Log In' }).click();
    await expect(gus.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await menu(gus).getByRole('link', { name: 'Users' }).click();
    await expect(gus.locator('.wp-list-table')).toContainText('admin@example.test');
    await menu(gus).getByRole('link', { name: 'Accounts' }).click();
    await expect(gus.locator('.wp-list-table')).toContainText('Ada Admin');

    // His role is taken away. His next click is refused, as a page of its own: the pages he had open are gone
    // with the document that drew them, and each step back asks the server, which refuses again.
    await setRole('_none');
    // Something only this document holds, to tell it from the next one.
    await gus.evaluate(() => {
        (window as unknown as { drawn: boolean }).drawn = true;
    });
    await menu(gus).getByRole('link', { name: 'Dashboard' }).click();
    await expect(gus.getByRole('heading', { name: refused })).toBeVisible();
    // The refusal came as a document of its own, not drawn into the one that held his pages.
    expect(await gus.evaluate(() => (window as unknown as { drawn?: boolean }).drawn)).toBeUndefined();
    for (const _ of [1, 2, 3]) {
        await gus.goBack();
        // What each step back comes to rest on is the refusal. Waiting for that first matters: "the list is
        // not there" is also true of a page that hasn't drawn yet.
        await gus.waitForLoadState('networkidle');
        await expect(gus.getByRole('heading', { name: refused })).toBeVisible();
        await expect(gus.locator('body')).not.toContainText('admin@example.test');
        await expect(gus.locator('body')).not.toContainText('Ada Admin');
        await expect(gus.locator('body')).not.toContainText('Howdy');
    }
    await theirs.close();

    // Left as it was found.
    await page.getByRole('link', { name: 'All Users' }).click();
    await page.getByRole('searchbox', { name: 'Search Users' }).fill('rex');
    await page.getByRole('button', { name: 'Search Users' }).click();
    await expect(page).toHaveURL('/admin/users?s=rex');
    await expect(page.locator('.wp-list-table tbody tr')).toHaveCount(1);
    await page.getByRole('checkbox', { name: 'Select Rex Rowe' }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('status')).toHaveText('1 user deleted.');
});

test('a form opened before someone else changed the role saves nothing of itself', async ({ page, browser }) => {
    await signIn(page, 'admin@example.test');
    await menu(page).getByRole('link', { name: 'Roles' }).click();
    await page.getByRole('link', { name: 'Add Role' }).click();
    await page.getByLabel('Name').fill('drafts');
    await page.getByLabel('Enter the admin').check();
    await page.getByLabel('See the list of users').check();
    await page.getByRole('button', { name: 'Add Role' }).click();
    await expect(page.getByRole('status')).toHaveText('Role added.');

    // The form is opened here, showing both capabilities.
    await page.getByRole('link', { name: 'Edit drafts' }).click();
    await expect(page.getByLabel('See the list of users')).toBeChecked();

    // In another window the list of users is taken from the role.
    const theirs = await browser.newContext();
    const other = await theirs.newPage();
    await signIn(other, 'admin@example.test');
    await menu(other).getByRole('link', { name: 'Roles' }).click();
    await other.getByRole('link', { name: 'Edit drafts' }).click();
    await other.getByLabel('See the list of users').uncheck();
    await other.getByRole('button', { name: 'Update Role' }).click();
    await expect(other.getByRole('status')).toHaveText('Role updated.');
    await theirs.close();

    // The first form still shows it ticked. Saved as it stands, it would give it back.
    await page.getByLabel('See the installed packages').check();
    await page.getByRole('button', { name: 'Update Role' }).click();
    await expect(page.getByRole('alert')).toContainText('Role was changed after this form was opened, so nothing was saved.');
    // The form is drawn again as the role is now, and what was ticked in the old one is gone with it.
    await expect(page.getByLabel('See the list of users')).not.toBeChecked();
    await expect(page.getByLabel('See the installed packages')).not.toBeChecked();
    await page.reload();
    await expect(page.getByLabel('See the list of users')).not.toBeChecked();
    await expect(page.getByLabel('See the installed packages')).not.toBeChecked();

    // From the form as it is now, the change is taken.
    await page.getByLabel('See the installed packages').check();
    await page.getByRole('button', { name: 'Update Role' }).click();
    await expect(page.getByRole('status')).toHaveText('Role updated.');
    await expect(page.getByLabel('See the installed packages')).toBeChecked();
    await expect(page.getByLabel('See the list of users')).not.toBeChecked();

    await page.getByRole('link', { name: 'All Roles' }).click();
    await page.getByRole('checkbox', { name: 'Select drafts' }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    page.once('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('status')).toHaveText('1 role deleted.');
});
