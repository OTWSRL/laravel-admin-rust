import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page, email: string, password = PASSWORD) {
    await page.goto('/admin');
    await expect(page).toHaveURL('/admin/login');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(password);
    await page.getByRole('button', { name: 'Log In' }).click();
}

test('a guest lands on the styled sign-in page', async ({ page }) => {
    await page.goto('/admin');

    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByRole('heading', { name: 'OTW Admin' })).toBeVisible();
    await expect(page).toHaveTitle('Log In · OTW Admin');
    // The stylesheet loaded: the form sits in WordPress's narrow column.
    const width = await page.locator('#login').evaluate((element) => element.getBoundingClientRect().width);
    expect(width).toBeLessThan(400);
    await expect(page.locator('#adminmenu')).toHaveCount(0);
});

test('a wrong password is refused with a message', async ({ page }) => {
    await signIn(page, 'admin@example.test', 'not-the-password');

    await expect(page.getByRole('alert')).toContainText('These credentials do not match our records.');
    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByLabel('Password')).toHaveValue('');
});

test('an administrator signs in, moves around without reloading, and signs out', async ({ page }) => {
    await signIn(page, 'admin@example.test');

    await expect(page).toHaveURL('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await expect(page.locator('#wpadminbar')).toContainText('Howdy, Ada Admin');
    const dashboard = page.locator('#adminmenu').getByRole('link', { name: 'Dashboard' });
    await expect(dashboard).toHaveAttribute('aria-current', 'page');

    // A click in the menu is an Inertia visit: the document, and this mark on it, stay.
    await page.evaluate(() => {
        (window as unknown as { mark: string }).mark = 'kept';
    });
    const visit = page.waitForResponse((response) => response.url().endsWith('/admin') && response.request().method() === 'GET');
    await dashboard.click();
    expect((await visit).status()).toBe(200);
    expect(await page.evaluate(() => (window as unknown as { mark?: string }).mark)).toBe('kept');

    // The folded menu is remembered across a full reload.
    await page.getByRole('button', { name: 'Collapse Menu' }).click();
    await expect(page.locator('.cms-admin')).toHaveClass(/folded/);
    await page.reload();
    await expect(page.locator('.cms-admin')).toHaveClass(/folded/);
    await page.locator('#collapse-button').click();
    await expect(page.locator('.cms-admin')).not.toHaveClass(/(^| )folded/);

    await page.getByRole('button', { name: /Howdy, Ada Admin/ }).click();
    await page.getByRole('button', { name: 'Log Out' }).click();
    await expect(page).toHaveURL('/admin/login');

    await page.goto('/admin');
    await expect(page).toHaveURL('/admin/login');
});

test('a user without the right is refused and sees no menu', async ({ page }) => {
    await signIn(page, 'reader@example.test');

    await expect(page.getByRole('heading', { name: 'Sorry, you are not allowed to access this page.' })).toBeVisible();
    await expect(page.locator('#adminmenu')).toHaveCount(0);
    await expect(page.locator('body')).not.toContainText('Howdy');

    await page.getByRole('button', { name: 'log out' }).click();
    await expect(page).toHaveURL('/admin/login');
});

test("the site's own pages are untouched", async ({ page }) => {
    const response = await page.goto('/');

    expect(response?.status()).toBe(200);
    await expect(page.locator('body')).toHaveText("The site's own home page.");
    expect(await page.locator('link[rel=stylesheet], script[src]').count()).toBe(0);
});
