import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/**
 * Forms that the application answers without reading them: "Log Out", and whatever is sent once the session is over. A
 * browser sends such a form a moment after the headers in front of it. Where the application is through before that and
 * closes the connection, Chromium has the answer all the same, and Safari has none and stays where it is. It is a race,
 * so each of these is done several times (see playwright.config.ts for running Firefox and WebKit).
 */

const TIMES = 6;

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

test('whoever logs out is led to the sign-in page, each time', async ({ page }) => {
    for (let time = 0; time < TIMES; time++) {
        await signIn(page);
        await page.getByRole('button', { name: /Howdy/ }).click();
        await page.getByRole('button', { name: 'Log Out' }).click();
        await expect(page).toHaveURL('/admin/login');
        await expect(page.locator('#adminmenu')).toHaveCount(0);
    }
});

test('a form that is sent once the session is over leads to the sign-in page, each time', async ({ page, baseURL }) => {
    for (let time = 0; time < TIMES; time++) {
        await signIn(page);
        await page.goto('/admin/printers/new');
        await page.getByLabel('Name').fill('Nobody adds this');
        // As from another browser: nothing in this page hears of it.
        const token = (await page.context().cookies()).find((one) => one.name === 'XSRF-TOKEN');
        const out = await page.request.post('/admin/logout', {
            headers: { 'X-XSRF-TOKEN': decodeURIComponent(token?.value ?? ''), Origin: baseURL! },
            maxRedirects: 0,
        });
        expect(out.status()).toBeLessThan(400);
        await page.getByRole('button', { name: 'Add Printer' }).click();
        await expect(page).toHaveURL('/admin/login');
    }
});
