import { expect, test } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

test('the packages screen lists what the application is built from', async ({ page }) => {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await page.locator('#adminmenu').getByRole('link', { name: 'Packages' }).click();

    await expect(page.getByRole('heading', { name: 'Packages', level: 1 })).toBeVisible();
    const rows = page.locator('.wp-list-table tbody tr');
    await expect(rows.first().locator('td.column-name strong')).toHaveText('laravel-rust');
    await expect(rows.first().locator('td.column-kind')).toHaveText('Framework');
    const admin = rows.filter({ hasText: 'otwdesign-laravel-admin' });
    await expect(admin.locator('td.column-kind')).toHaveText('Laravel package');
    await expect(admin.locator('td.column-source')).toHaveText('local');

    // A list only: nothing to tick, nothing to add.
    await expect(page.getByRole('checkbox')).toHaveCount(0);
    await expect(page.getByRole('link', { name: 'Add Package' })).toHaveCount(0);

    await page.getByRole('navigation', { name: 'Packages views' }).getByRole('link', { name: 'Laravel packages' }).click();
    await expect(page).toHaveURL('/admin/packages?view=laravel');
    await expect(rows.locator('td.column-name strong')).toHaveText([
        'laravel-rust',
        'otwdesign-laravel-admin',
        'spatie-laravel-permission',
    ]);
});
