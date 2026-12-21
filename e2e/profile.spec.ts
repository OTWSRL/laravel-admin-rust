import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page, email: string, password: string) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(password);
    await page.getByRole('button', { name: 'Log In' }).click();
}

async function openProfile(page: Page, howdy: string) {
    await page.getByRole('button', { name: new RegExp(`Howdy, ${howdy}`) }).click();
    await page.getByRole('link', { name: 'Edit Profile' }).click();
    await expect(page).toHaveURL('/admin/profile');
    await expect(page.getByRole('heading', { name: 'Edit Profile', level: 1 })).toBeVisible();
}

/** The password this test gives Cara for a while. It exists only in the throwaway database. */
const THEIRS = 'cara-only-password-2';

test('an editor changes their own name and password, and nothing else is theirs to change', async ({ page }) => {
    // Cara is an editor: she has no part in the Users screen, and her own account is hers to keep.
    await signIn(page, 'cara@example.test', PASSWORD);
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await openProfile(page, 'Cara Cole');
    await expect(page).toHaveTitle('Edit Profile · OTW Admin');
    await expect(page.getByLabel('Name')).toHaveValue('Cara Cole');
    // The address she signs in by is shown, and is an administrator's to change.
    await expect(page.getByLabel('Email')).toHaveValue('cara@example.test');
    await expect(page.getByLabel('Email')).toBeDisabled();
    await expect(page.locator('#field-password')).toHaveValue('');
    // It is a form of one: no role, no list to go back to.
    await expect(page.locator('#field-role')).toHaveCount(0);
    await expect(page.getByRole('link', { name: /^All / })).toHaveCount(0);

    // A problem is shown beside its field, and nothing is saved.
    await page.locator('#field-password').fill('short');
    await page.getByRole('button', { name: 'Update Profile' }).click();
    await expect(page.locator('#field-password-error')).toHaveText('Password must be at least 8 characters.');
    await expect(page.locator('#field-password')).toHaveValue('');

    // A new name shows at once in the bar above.
    await page.getByLabel('Name').fill('Cara Cole-Day');
    await page.getByRole('button', { name: 'Update Profile' }).click();
    await expect(page.getByRole('status')).toHaveText('Profile updated.');
    await expect(page.locator('#wpadminbar')).toContainText('Howdy, Cara Cole-Day');

    // A new password: she stays signed in, and it is the one that signs in from then on.
    await page.locator('#field-password').fill(THEIRS);
    await page.getByRole('button', { name: 'Update Profile' }).click();
    await expect(page.getByRole('status')).toHaveText('Profile updated.');
    await page.locator('#adminmenu').getByRole('link', { name: 'Dashboard' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await page.getByRole('button', { name: /Howdy, Cara Cole-Day/ }).click();
    await page.getByRole('button', { name: 'Log Out' }).click();
    await expect(page).toHaveURL('/admin/login');
    await signIn(page, 'cara@example.test', PASSWORD);
    await expect(page.getByRole('alert')).toContainText('These credentials do not match our records.');
    await signIn(page, 'cara@example.test', THEIRS);
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();

    // Left as it was found, for the tests that sign in as her.
    await openProfile(page, 'Cara Cole-Day');
    await page.getByLabel('Name').fill('Cara Cole');
    await page.locator('#field-password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Update Profile' }).click();
    await expect(page.getByRole('status')).toHaveText('Profile updated.');
    await expect(page.locator('#wpadminbar')).toContainText('Howdy, Cara Cole');
});
