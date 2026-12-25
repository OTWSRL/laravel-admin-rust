import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/**
 * What the example site's own packages add to the admin: a step after the password (a watchword), sections on Profile
 * and Edit User, and a settings screen. The admin draws all three from data, in a file of its own.
 */

async function signIn(page: Page, email: string) {
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
}

async function signOut(page: Page) {
    await page.context().clearCookies();
}

/** Every problem the page's policy or a script had. */
function problems(page: Page): string[] {
    const heard: string[] = [];
    page.on('pageerror', (error) => heard.push(String(error)));
    page.on('console', (message) => {
        if (/Content.Security.Policy|Refused to/i.test(message.text())) heard.push(message.text());
    });

    return heard;
}

test('a word is set up on Profile, asked for at the next sign-in, and taken away by a manager', async ({ page }) => {
    const heard = problems(page);
    await signIn(page, 'cara@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/profile');
    const section = page.getByRole('region', { name: 'Watchword' });
    await expect(section.getByRole('heading', { name: 'Watchword' })).toBeVisible();

    // What is wrong is said at its field, and what was typed stays.
    await section.getByLabel('Watchword', { exact: true }).fill('short');
    await section.getByLabel('Watchword', { exact: true }).press('Enter');
    await expect(section.getByRole('alert')).toHaveText('A watchword has 6 letters or more, and no spaces.');
    await expect(section.getByLabel('Watchword', { exact: true })).toHaveValue('short');
    await expect(section.getByLabel('Watchword', { exact: true })).toBeFocused();
    await section.getByLabel('Watchword', { exact: true }).fill('marmalade');
    await section.getByRole('button', { name: 'Set watchword' }).click();
    await expect(section.getByRole('status')).toContainText('Your watchword is set.');
    await expect(section.getByRole('button', { name: 'Remove' })).toBeVisible();
    // This session goes on.
    await page.goto('/admin/profile');
    await expect(section.getByText('Set', { exact: true })).toBeVisible();

    await signOut(page);
    await signIn(page, 'cara@example.test');
    await expect(page).toHaveURL('/admin/login/code');
    await expect(page.getByRole('heading', { name: "Verify it's you" })).toBeVisible();
    await expect(page).toHaveTitle(/Verify it's you/);
    const code = page.getByLabel('Code');
    await expect(code).toBeFocused();
    await expect(code).toHaveAttribute('autocomplete', 'one-time-code');
    // The admin is closed meanwhile: its address leads back to signing in.
    const other = await page.context().newPage();
    await other.goto('/admin/profile');
    await expect(other).toHaveURL('/admin/login');
    await other.close();

    await code.fill('marmelade');
    await page.getByRole('button', { name: 'Verify' }).click();
    await expect(page.getByRole('alert')).toHaveText("That code isn't right.");
    await expect(code).toHaveValue('');
    await expect(code).toBeFocused();
    await code.fill('marmalade');
    await code.press('Enter');
    await expect(page.locator('#adminmenu')).toBeVisible();
    // They land where they were going: the page the other tab asked for.
    await expect(page).toHaveURL('/admin/profile');

    // A manager takes it away. The password is asked for in the page, each time.
    await signOut(page);
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/users?s=cara');
    await page.getByRole('link', { name: 'Cara Cole' }).first().click();
    page.on('dialog', (dialog) => void dialog.accept());
    await section.getByRole('button', { name: 'Remove it for them' }).click();
    await section.getByLabel('Your password').fill('not it');
    await section.getByRole('button', { name: 'Confirm' }).click();
    await expect(section.getByRole('alert')).toHaveText("That isn't your password.");
    await section.getByLabel('Your password').fill(PASSWORD);
    await section.getByRole('button', { name: 'Confirm' }).click();
    await expect(section.getByRole('status')).toHaveText('The watchword was removed.');
    await expect(section.getByText('Not set')).toBeVisible();
    await signOut(page);
    await signIn(page, 'cara@example.test');
    await expect(page).toHaveURL('/admin');
    expect(heard).toEqual([]);
});

test('a sign-in can be left at the code page and begun again', async ({ page }) => {
    await signIn(page, 'dev@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/profile');
    const section = page.getByRole('region', { name: 'Watchword' });
    await section.getByLabel('Watchword', { exact: true }).fill('marmalade');
    await section.getByRole('button', { name: 'Set watchword' }).click();
    await expect(section.getByRole('status')).toBeVisible();
    await signOut(page);
    await signIn(page, 'dev@example.test');
    await page.getByRole('link', { name: 'Back to log in' }).click();
    await expect(page.getByLabel('Email Address')).toBeVisible();

    await signIn(page, 'dev@example.test');
    await page.getByLabel('Code').fill('marmalade');
    await page.getByRole('button', { name: 'Verify' }).click();
    await expect(page.locator('#adminmenu')).toBeVisible();
    await page.goto('/admin/profile');
    page.on('dialog', (dialog) => void dialog.accept());
    await section.getByRole('button', { name: 'Remove' }).click();
    await section.getByLabel('Your password').fill(PASSWORD);
    await section.getByRole('button', { name: 'Confirm' }).click();
    await expect(section.getByRole('status')).toHaveText('The watchword was removed.');
});

/** One dark square. */
const PNG = Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==',
    'base64',
);

test('the library opens for a form once the code is right, and its pictures come from where they are kept', async ({
    page,
    browserName,
}) => {
    const heard = problems(page);
    // An administrator of this test's own, since nobody else signs in with a watchword.
    const run = `${browserName}-${Date.now().toString(36)}`;
    const email = `ivy-${run}@example.test`;
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/users/new');
    await page.getByLabel('Name').fill(`Ivy ${run}`);
    await page.getByLabel('Email').fill(email);
    await page.locator('#field-password').fill(PASSWORD);
    await page.locator('#field-role').selectOption('administrator');
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.getByRole('status')).toHaveText('User added.');
    await signOut(page);
    await signIn(page, email);
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/profile');
    const section = page.getByRole('region', { name: 'Watchword' });
    await section.getByLabel('Watchword', { exact: true }).fill('marmalade');
    await section.getByRole('button', { name: 'Set watchword' }).click();
    await expect(section.getByRole('status')).toBeVisible();
    await signOut(page);

    // The form was asked for first, so the code leads to it.
    await page.goto('/admin/covers/new');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page).toHaveURL('/admin/login/code');
    const pick = '/admin/files/pick?pictures=1';
    const asked = () => page.evaluate(async (at) => (await fetch(at, { headers: { Accept: 'application/json' } })).status, pick);
    expect(await asked()).toBe(401);
    await page.getByLabel('Code').fill('marmalade');
    await page.getByRole('button', { name: 'Verify' }).click();
    await expect(page).toHaveURL('/admin/covers/new');
    expect(await asked()).toBe(200);

    // The page has the policy of a page with pictures from the other site, not the code page's.
    const picture = page.getByRole('group', { name: 'Picture', exact: true });
    await picture.getByRole('button', { name: 'Set picture' }).click();
    const dialog = page.getByRole('dialog', { name: 'Picture' });
    await dialog.getByRole('tab', { name: 'Upload files' }).click();
    await dialog
        .locator('input[type=file]')
        .setInputFiles({ name: `far-ivy-${run}.png`, mimeType: 'image/png', buffer: PNG });
    await dialog.getByRole('button', { name: 'Set picture', exact: true }).click();
    await expect(picture.locator('img')).toHaveAttribute('src', /^http:\/\/localhost:8765\/kept\//);
    await expect.poll(() => picture.locator('img').evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(1);
    await page.getByLabel('Name').fill(`Ivy's ${run}`);
    await page.getByRole('button', { name: 'Add Cover' }).click();
    await expect(page.getByRole('status')).toBeVisible();
    expect(heard).toEqual([]);

    // She leaves as she came.
    await signOut(page);
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto(`/admin/users?s=${email}`);
    page.on('dialog', (asks) => void asks.accept());
    await page.getByRole('checkbox', { name: `Select Ivy ${run}` }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(page.getByRole('status')).toHaveText('1 user deleted.');
});

test('a section that has nothing to do with signing in', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/profile');
    const section = page.getByRole('region', { name: 'Signature' });
    const line = section.getByLabel('Signature', { exact: true });
    await line.fill('Yours, <b>Ada</b>');
    await section.getByRole('button', { name: 'Save signature' }).click();
    await expect(section.getByRole('status')).toHaveText('Signature saved.');
    await page.reload();
    await expect(line).toHaveValue('Yours, <b>Ada</b>');
    // The form over it is a form of its own.
    await page.getByRole('button', { name: 'Update Profile' }).click();
    await expect(page.getByRole('status').first()).toContainText('updated');
    await expect(line).toHaveValue('Yours, <b>Ada</b>');
});

test('a settings screen shows a field for the choices it is for', async ({ page }) => {
    const heard = problems(page);
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/notes');
    await page.locator('#adminmenu').getByRole('link', { name: 'Reminders' }).click();
    await expect(page.getByRole('heading', { name: 'Reminders', level: 1 })).toBeVisible();
    const reminds = page.getByLabel('Remind about old drafts');
    const every = page.getByLabel('How often');
    const days = page.getByLabel('How many days');
    await reminds.uncheck();
    await expect(every).toBeHidden();
    await reminds.check();
    // The boxes of a list stand under one another.
    const [admin, editor] = [await page.getByLabel('Administrator').boundingBox(), await page.getByLabel('Editor').boundingBox()];
    expect(editor!.y).toBeGreaterThanOrEqual(admin!.y + admin!.height);
    expect(Math.abs(editor!.x - admin!.x)).toBeLessThan(1);
    // Another engine may have been here before, and what it saved is kept.
    await every.selectOption('Every week');
    await expect(days).toBeHidden();
    await every.selectOption('Every few days');
    await days.fill('0');
    await page.getByLabel('Editor').check();
    // This screen takes the person's own password with each save. It is said beside its box, and nothing typed is lost.
    const password = page.getByLabel('Your password');
    const alert = page.getByRole('alert').filter({ hasText: /./ });
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(alert).toHaveText('Type your password to go on.');
    await expect(password).toBeFocused();
    await password.fill('not theirs');
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(alert).toHaveText("That isn't your password.");
    await expect(password).toHaveValue('');
    await expect(days).toHaveValue('0');
    await password.fill(PASSWORD);
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(alert).toHaveText('A whole number of days, from 1 to 365.');
    await expect(password).toHaveValue('');
    await expect(days).toHaveValue('0');
    await expect(page.getByLabel('Editor')).toBeChecked();
    await days.fill('5');
    await password.fill(PASSWORD);
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(page.getByRole('status')).toHaveText('Settings saved.');
    await page.reload();
    await expect(days).toHaveValue('5');
    await expect(page.getByLabel('Editor')).toBeChecked();
    await reminds.uncheck();
    // Enter in the box saves, as in any form.
    await password.fill(PASSWORD);
    await password.press('Enter');
    await expect(page.getByRole('status')).toHaveText('Settings saved.');
    expect(heard).toEqual([]);
});

test('only the pages that show what a package adds fetch the file that draws it', async ({ page }) => {
    const files: string[] = [];
    page.on('request', (request) => {
        const file = new URL(request.url()).pathname.split('/').at(-1)!;
        if (file.endsWith('.js')) files.push(file);
    });
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    for (const path of ['/admin/users', '/admin/roles', '/admin/notes']) {
        await page.goto(path);
        await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
    }
    expect(files).not.toContain('panels.js');
    await page.goto('/admin/profile');
    await expect(page.getByRole('region', { name: 'Signature' })).toBeVisible();
    expect(files.filter((name) => name === 'panels.js')).toHaveLength(1);
});
