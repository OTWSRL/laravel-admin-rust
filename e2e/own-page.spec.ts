import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/**
 * Pages of a package's own in the admin's frame: the example's stationery cupboard, which the admin draws from a card,
 * and its floor plan, which has HTML, a stylesheet and a script of its own.
 */

async function signIn(page: Page, email: string) {
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page).toHaveURL('/admin');
}

/** Everything a script failed at, and nothing the page's policy refused: the floor plan has two such things on purpose. */
function errors(page: Page): string[] {
    const heard: string[] = [];
    page.on('pageerror', (error) => heard.push(String(error)));

    return heard;
}

/** The scripts fetched since. */
function scripts(page: Page): string[] {
    const fetched: string[] = [];
    page.on('request', (request) => {
        const { pathname } = new URL(request.url());
        if (pathname.endsWith('.js')) fetched.push(pathname);
    });

    return fetched;
}

const current = (page: Page) => page.locator('#adminmenu [aria-current="page"]');

test('a page that a card draws: its place in the frame, its buttons, and the address it was opened at', async ({
    page,
}) => {
    const heard = errors(page);
    const fetched = scripts(page);
    await signIn(page, 'admin@example.test');
    await page.locator('#adminmenu').getByRole('link', { name: 'Cupboard' }).click();
    await expect(page).toHaveURL('/admin/cupboard');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('What is left in the cupboard');
    await expect(page).toHaveTitle(/^What is left in the cupboard · /);
    await expect(current(page)).toHaveText('Cupboard');
    const pens = page.locator('tr', { hasText: 'pens' });
    await expect(pens).toBeVisible();
    // What draws it is the file that a section, a settings screen and a box on the Dashboard are drawn by: the browser
    // has it from there, or fetches it now, and once.
    const files = fetched.map((path) => path.split('/').pop());
    expect(files.filter((name) => name === 'panels.js')).toHaveLength(1);
    expect(files).not.toContain('frame.js');

    // A wrong number is said at its field, and what was typed stays.
    const many = page.getByLabel('How many of each');
    await many.fill('0');
    await page.getByRole('button', { name: 'Fill it up' }).click();
    await expect(page.locator('#wpbody-content').getByRole('alert')).toHaveText('A number from 1 to 99.');
    await expect(many).toHaveValue('0');
    await many.fill('2');
    await many.press('Enter');
    await expect(page.getByRole('status')).toContainText('The cupboard is full.');
    await expect(pens).toContainText('2');

    // Under an address with a question in it the page is asked that again after each button.
    await page.goto('/admin/cupboard?only=pens');
    await expect(pens).toBeVisible();
    await expect(page.locator('tr', { hasText: 'envelopes' })).toHaveCount(0);
    await expect(current(page)).toHaveText('Cupboard');
    for (const left of ['1', '0']) {
        await pens.getByRole('button', { name: 'Take one' }).click();
        await expect(page.getByRole('status')).toContainText('Taken.');
        await expect(pens).toContainText(left);
        await expect(page.locator('tr', { hasText: 'envelopes' })).toHaveCount(0);
    }
    await expect(pens.getByRole('button')).toHaveCount(0);

    // Someone who may only take isn't offered to fill it, and someone without either has no such page.
    await page.context().clearCookies();
    await signIn(page, 'cara@example.test');
    await page.goto('/admin/cupboard');
    await expect(page.locator('tr', { hasText: 'envelopes' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Fill it up' })).toHaveCount(0);
    await expect(page.locator('#adminmenu').getByRole('link', { name: 'Floor plan' })).toHaveCount(0);
    expect((await page.goto('/admin/floor-plan'))?.status()).toBe(403);
    expect(heard).toEqual([]);
});

test('a page with HTML of its own: its styles, its script, its form and its place in the menu', async ({
    page,
    browserName,
}) => {
    const heard = errors(page);
    await signIn(page, 'admin@example.test');
    const spacing = () =>
        page.getByRole('heading', { level: 1 }).evaluate((heading) => getComputedStyle(heading).letterSpacing);
    const fetched = scripts(page);
    await page.locator('#adminmenu').getByRole('link', { name: 'Floor plan' }).click();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 1');
    await expect(page).toHaveTitle(/^Floor 1 · /);
    await expect(current(page)).toHaveText('Floor plan');
    const desks = page.locator('.floor-desks li');
    await expect(desks).toHaveCount(6);
    // Its stylesheet counts, and its script has run, by the time it is seen.
    await expect(page.locator('.floor-desks')).toHaveCSS('display', 'grid');
    expect(await spacing()).toBe('1px');
    await expect(page.locator('body')).toHaveClass(/has-floor-plan/);
    expect(fetched.map((path) => path.split('/').pop())).toEqual(['frame.js', 'plan.js']);

    // A name from outside is text, whatever is in it. What the page's own HTML tries to run, the policy refuses.
    const name = 'Bo <b onclick="steal()">Berg</b>';
    await expect(desks.nth(1)).toContainText(name);
    await expect(page.locator('.floor-desks b')).toHaveCount(0);
    await desks.nth(1).getByRole('button').click();
    await expect(page.locator('.floor-said')).toHaveText(`${name} sits there.`);
    await expect(page).toHaveTitle(/^Floor 1 · /);

    // An address below the page's: the same item is the one that is marked. The visit loads no new document.
    await page.evaluate(() => ((window as unknown as { was: boolean }).was = true));
    await page.getByRole('link', { name: 'Floor 2' }).click();
    await expect(page).toHaveURL('/admin/floor-plan/2');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 2');
    await expect(page).toHaveTitle(/^Floor 2 · /);
    await expect(current(page)).toHaveText('Floor plan');
    await expect(desks.nth(0)).toHaveText('Desk 1 Free');
    expect(await page.evaluate(() => (window as unknown as { was?: boolean }).was)).toBe(true);
    await desks.nth(0).getByRole('button').click();
    await expect(page.locator('.floor-said')).toHaveText('Nobody sits there.');

    // Its form posts as any form does: what is wrong is said, and so is what was done.
    await page.getByLabel('Name', { exact: true }).fill('');
    await page.getByRole('button', { name: 'Give them this desk' }).click();
    await expect(page.locator('.field-error')).toBeVisible();
    await page.getByLabel('Name', { exact: true }).fill(`Zoë <i> ${browserName}`);
    await page.getByLabel('Desk', { exact: true }).fill('3');
    await page.getByRole('button', { name: 'Give them this desk' }).click();
    await expect(page.locator('.notice')).toContainText(`Zoë <i> ${browserName} has desk 3.`);
    await expect(page).toHaveURL('/admin/floor-plan/2');
    await expect(desks.nth(2)).toContainText(`Zoë <i> ${browserName}`);

    // It leaves nothing behind on the page that comes after it, and is whole again on the way back.
    await page.locator('#adminmenu').getByRole('link', { name: 'Cupboard' }).click();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('What is left in the cupboard');
    await expect(page.locator('tr', { hasText: 'pens' })).toBeVisible();
    await expect(page.locator('body')).not.toHaveClass(/has-floor-plan/);
    expect(await spacing()).not.toBe('1px');
    await expect(page.locator('link[href*="plan.css"]')).toHaveCount(0);
    await page.goBack();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 2');
    await expect(desks).toHaveCount(6);
    await expect(page.locator('body')).toHaveClass(/has-floor-plan/);
    await expect(page.locator('link[href*="plan.css"]')).toHaveCount(1);
    expect(heard).toEqual([]);
});

test('a page whose files do not come is shown without them', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await page.route(/plan\.(css|js)/, (route) => route.abort());
    await page.goto('/admin/floor-plan');
    await expect(page.locator('.floor-desks li')).toHaveCount(6);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 1');
    // Nor does it wait for a stylesheet that says nothing.
    await page.unroute(/plan\.(css|js)/);
    await page.route(/plan\.css/, () => {});
    await page.reload();
    await expect(page.locator('.floor-desks li')).toHaveCount(6);
    await page.unrouteAll({ behavior: 'ignoreErrors' });
    // Without the file that draws it, its place is empty, and the frame stands.
    await page.route(/frame\.js/, (route) => route.abort());
    await page.reload();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 1');
    await expect(current(page)).toHaveText('Floor plan');
    await expect(page.locator('.floor-desks')).toHaveCount(0);
});
