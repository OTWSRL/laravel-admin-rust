import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/** A list whose records stand under each other, on the genres: each after its own one, over more than one page. */

/** The genres are kept while the server runs: names that no other engine's run gives. */
const run = Date.now().toString(36);
const [music, jazz] = [`Music ${run}`, `Jazz ${run}`];
const PER_PAGE = 20;
const kinds = Array.from({ length: PER_PAGE + 5 }, (_, at) => `Kind ${String(at).padStart(2, '0')} ${run}`);

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

const parent = (page: Page) => page.getByRole('combobox', { name: 'Parent Genre' });
const row = (page: Page, name: string) => page.getByRole('row').filter({ has: page.getByRole('link', { name: `Edit ${name}`, exact: true }) });
/** The title of a row as it is read out: everything of it but the dashes. */
const read = (page: Page, name: string) =>
    row(page, name)
        .locator('strong')
        .evaluate((title) => {
            const copy = title.cloneNode(true) as HTMLElement;
            copy.querySelectorAll('[aria-hidden]').forEach((hidden) => hidden.remove());
            return copy.textContent;
        });

async function add(page: Page, name: string, under?: string) {
    await page.goto('/admin/genres');
    await page.getByLabel('Name').fill(name);
    if (under) await parent(page).selectOption({ label: under });
    await page.getByRole('button', { name: 'Add Genre' }).click();
    await expect(page.getByRole('status')).toContainText('Genre added.');
}

/** Music, jazz under it, and more kinds under that than a page has rows. The kinds are sent as the form sends them. */
async function genres(page: Page) {
    await add(page, music);
    await add(page, jazz, music);
    await page.goto('/admin/genres');
    const under = await parent(page).getByRole('option', { name: jazz }).getAttribute('value');
    const statuses = await page.evaluate(
        async ([under, names]) => {
            const token = decodeURIComponent(/XSRF-TOKEN=([^;]+)/.exec(document.cookie)?.[1] ?? '');
            const statuses: number[] = [];
            for (const name of names) {
                const body = new URLSearchParams({ 'values[name]': name, 'values[under]': under });
                const headers = { 'X-XSRF-TOKEN': token };
                statuses.push((await fetch('/admin/genres', { method: 'POST', headers, body })).status);
            }

            return statuses;
        },
        // The newest under one stands first, so the last goes first.
        [under!, [...kinds].reverse()] as const,
    );
    expect(new Set(statuses)).toEqual(new Set([200]));
}

/** Opens the page of the list that begins inside jazz. Whatever other tests added is before it. */
async function inside(page: Page): Promise<number> {
    for (let paged = 1; ; paged += 1) {
        await page.goto(`/admin/genres?paged=${paged}`);
        await expect(page.getByRole('table')).toBeVisible();
        const first = await page.locator('tbody tr').first().textContent();
        if (first?.includes('from an earlier page') && first.includes(music)) return paged;
        expect(paged, 'a page that begins inside jazz').toBeLessThan(9);
    }
}

test.describe.configure({ mode: 'serial' });

test('a genre stands under its own one, and a page that begins below it says where one is', async ({ page }) => {
    await signIn(page);
    await genres(page);
    const paged = await inside(page);

    // Those above come first, named and with a way to them, and nothing to be done to them here.
    const rows = page.locator('tbody tr');
    await expect(rows.nth(0)).toContainText(`${music} (from an earlier page)`);
    await expect(rows.nth(1)).toContainText(`— ${jazz}, child of ${music} (from an earlier page)`);
    for (const above of [0, 1]) {
        await expect(rows.nth(above).getByRole('checkbox')).toHaveCount(0);
        await expect(rows.nth(above).getByRole('button', { name: 'Delete' })).toHaveCount(0);
        await expect(rows.nth(above).getByRole('link')).toHaveCount(1);
    }
    const own = rows.nth(2);
    const name = (await own.getByRole('link').first().textContent())!;
    expect(kinds).toContain(name);
    await expect(own.locator('strong')).toHaveText(`— — ${name}, child of ${jazz}`);
    // Read out, it has no dashes, and the box says which it is.
    expect(await read(page, name)).toBe(`${name}, child of ${jazz}`);
    await expect(own.getByRole('checkbox', { name: `Select ${name}`, exact: true })).toBeVisible();
    await expect(page.getByRole('link', { name: `Edit ${name}`, exact: true })).toHaveCount(1);

    // On the page before, both are there as rows of their own, once.
    await page.goto(`/admin/genres?paged=${paged - 1}`);
    await expect(row(page, music).getByRole('checkbox')).toHaveCount(1);
    await expect(row(page, music)).not.toContainText('from an earlier page');
    expect(await read(page, jazz)).toBe(`${jazz}, child of ${music}`);
    expect(await read(page, music)).toBe(music);
});

test('“Select all” and an action leave the rows of an earlier page alone', async ({ page }) => {
    await signIn(page);
    await inside(page);
    const all = page.getByRole('checkbox', { name: 'Select all' }).first();
    // With the keyboard: from the drop-down on, the first box of the table is "Select all".
    await all.focus();
    await page.keyboard.press('Space');
    const boxes = page.locator('tbody input[type=checkbox]');
    const count = await boxes.count();
    expect(count).toBe((await page.locator('tbody tr').count()) - 2);
    expect(await boxes.evaluateAll((boxes) => boxes.every((box) => (box as HTMLInputElement).checked))).toBe(true);
    // Past those above, Tab goes from their links to the first box.
    await page.keyboard.press('Tab');
    const stops: string[] = [];
    for (let stop = 0; stop < 4; stop += 1) {
        stops.push(await page.evaluate(() => document.activeElement?.getAttribute('aria-label') ?? document.activeElement?.textContent ?? ''));
        await page.keyboard.press('Tab');
    }
    expect(stops.join('|')).toMatch(new RegExp(`Edit ${music}\\|Edit ${jazz}\\|Select Kind`));

    const [request] = await Promise.all([
        page.waitForRequest((request) => request.url().includes('/admin/genres/bulk')),
        (async () => {
            await page.getByLabel('Select bulk action').selectOption({ label: 'Delete' });
            await page.getByRole('button', { name: 'Apply' }).click();
        })(),
    ]);
    expect(request.postDataJSON().ids).toHaveLength(count);
    await expect(page.getByRole('status')).toHaveText('The genres were deleted.');
    // Both stand where they stood.
    await page.goto('/admin/genres');
    for (const name of [music, jazz]) {
        await expect(parent(page).getByRole('option', { name })).toHaveCount(1);
    }
});

test('at 360 pixels a deep row is whole, and what is left goes with an action', async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 740 });
    await signIn(page);
    await page.goto('/admin/genres');
    // Whichever page has jazz now, the kinds that are left stand under it.
    while ((await row(page, jazz).count()) === 0) await page.getByRole('link', { name: 'Next page' }).first().click();
    const wide = await page.evaluate(() => document.documentElement.scrollWidth);
    expect(wide).toBeLessThanOrEqual(360);
    const box = await row(page, jazz).getByRole('link').first().boundingBox();
    expect(box!.x).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width).toBeLessThanOrEqual(360);

    // Nothing of this test is left for the next.
    await page.setViewportSize({ width: 1280, height: 900 });
    for (;;) {
        await page.goto('/admin/genres');
        const mine = page.getByRole('row').filter({ hasText: run }).getByRole('checkbox');
        if ((await mine.count()) === 0) break;
        for (const one of await mine.all()) await one.check();
        await page.getByLabel('Select bulk action').selectOption({ label: 'Delete' });
        await page.getByRole('button', { name: 'Apply' }).click();
        await expect(page.getByRole('status')).toHaveText('The genres were deleted.');
    }
});
