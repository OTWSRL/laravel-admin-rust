import { devices, expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

// A phone does what a narrow window doesn't: it lays a page that says nothing of its width out as wide as a desk's.
const { viewport, isMobile, hasTouch, userAgent } = devices['Pixel 7'];
const WIDE = viewport.width;

test.use({ viewport, isMobile, hasTouch, userAgent });

/** That the page is as wide as the phone, and that nothing of it stands out of it. */
async function fits(page: Page, where: string) {
    const wide = await page.evaluate(() => [window.innerWidth, document.documentElement.scrollWidth]);
    expect(wide, where).toEqual([WIDE, WIDE]);
}

async function signIn(page: Page) {
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).tap();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

test('each page is as wide as the phone: before the sign-in and behind it', async ({ page }) => {
    for (const address of ['/admin/login', '/admin/login/lost-password']) {
        await page.goto(address);
        await expect(page.getByRole('heading', { name: 'OTW Admin' })).toBeVisible();
        await fits(page, address);
    }

    await signIn(page);
    await fits(page, 'the dashboard');
    const pages: [address: string, heading: string][] = [
        ['/admin/users', 'Users'],
        ['/admin/users/new', 'Add User'],
        ['/admin/roles/1/edit', 'Edit Role'],
        ['/admin/notes/new', 'Add Note'],
        ['/admin/files', 'Files'],
        ['/admin/settings/reminders', 'Reminders'],
        ['/admin/packages', 'Packages'],
        ['/admin/floor-plan', 'Floor 1'],
        ['/admin/no-such-page', "This admin page doesn't exist."],
    ];
    for (const [address, heading] of pages) {
        await page.goto(address);
        await expect(page.getByRole('heading', { name: heading, level: 1 })).toBeVisible();
        await fits(page, address);
    }
});

test('the menu stands behind its button, and the page keeps its ground under a longer menu', async ({ page }) => {
    await page.setViewportSize({ width: WIDE, height: 600 });
    await signIn(page);
    const users = page.locator('#adminmenu').getByRole('link', { name: 'Users', exact: true });
    await expect(users).toBeHidden();

    await page.getByRole('button', { name: 'Menu', exact: true }).tap();
    await expect(users).toBeVisible();
    const end = (name: string) => page.locator(name).evaluate((element) => element.getBoundingClientRect().bottom);
    expect(await end('#adminmenuwrap'), 'the menu of the example site is longer than its dashboard').toBeGreaterThan(await end('.cms-admin'));
    const ground = await page.locator('.cms-admin').evaluate((element) => getComputedStyle(element).backgroundColor);
    await expect(page.locator('body')).toHaveCSS('background-color', ground);

    await users.tap();
    await expect(page.getByRole('heading', { name: 'Users', level: 1 })).toBeVisible();
    await expect(users).toBeHidden();
});

test('an open menu that fits the phone makes the page no longer', async ({ page }) => {
    await page.setViewportSize({ width: WIDE, height: 1400 });
    await signIn(page);
    const scrolls = () => page.evaluate(() => document.documentElement.scrollHeight - window.innerHeight);
    expect(await scrolls()).toBe(0);
    await page.getByRole('button', { name: 'Menu', exact: true }).tap();
    await expect(page.locator('#adminmenu').getByRole('link', { name: 'Users', exact: true })).toBeVisible();
    expect(await scrolls()).toBe(0);
});

test('the menu of the account is as wide as the phone, and signs out', async ({ page }) => {
    await signIn(page);
    await page.locator('#wp-admin-bar-my-account').getByRole('button').first().tap();
    const out = page.getByRole('button', { name: 'Log Out' });
    await expect(out).toBeInViewport({ ratio: 1 });
    const open = (await page.locator('#wp-admin-bar-my-account .ab-sub-wrapper').boundingBox())!;
    expect([open.x, open.width]).toEqual([0, WIDE]);

    await out.tap();
    await expect(page).toHaveURL('/admin/login');
});

test('a box that says what went wrong keeps clear of the edges', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/no-such-page');
    const { x, width } = (await page.locator('.cms-die').boundingBox())!;
    expect(x).toBeGreaterThanOrEqual(10);
    expect(x + width).toBeLessThanOrEqual(WIDE - 10);
});
