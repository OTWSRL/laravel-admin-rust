import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/**
 * Where the menu stands beside a page that is scrolled, and what flies out of it, in windows it fits and in ones it doesn't:
 * with the styles alone, which each browser lays out by itself.
 */

/** Signs Ada in, in a window of this size. */
async function inWindow(page: Page, width: number, height: number) {
    await page.setViewportSize({ width, height });
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Scrolls the page to `to` and says where that is, how far it goes, and where the menu and the footer stand in the window. */
const scrolled = (page: Page, to: number) =>
    page.evaluate((to) => {
        window.scrollTo(0, to);
        const at = (selector: string) => document.querySelector(selector)!.getBoundingClientRect();
        return {
            y: window.scrollY,
            most: document.documentElement.scrollHeight - window.innerHeight,
            first: at('#adminmenu > li:first-child').top,
            last: at('#collapse-menu').bottom,
            content: at('#wpbody-content').bottom,
            footer: at('#wpfooter').bottom,
        };
    }, to);

/** That two places are one: a page ends at a part of a pixel, and a browser scrolls by whole ones. */
const same = (one: number, other: number, when = '') => expect(Math.abs(one - other), `${when}: ${one} and ${other}`).toBeLessThan(1);

// A page that is longer than the menu, and one that is shorter.
const LONG = { at: '/admin/roles/1/edit', heading: 'Edit Role' };
const SHORT = { at: '/admin/roles', heading: 'Roles' };

const open = async (page: Page, { at, heading }: typeof LONG) => {
    await page.goto(at);
    await expect(page.getByRole('heading', { name: heading, level: 1 })).toBeVisible();
};

// Above the menu's first entry and below its last.
const SPACE = 12;

test('a menu longer than the window goes along with the page until its last entry is seen, and stays there', async ({ page }) => {
    await inWindow(page, 1280, 620);
    await open(page, LONG);
    const top = await scrolled(page, 0);
    same(top.first, 32 + SPACE, 'under the bar');
    const hidden = top.last + SPACE - 620;
    expect(hidden).toBeGreaterThan(50);
    expect(top.most).toBeGreaterThan(hidden + 300);

    const half = await scrolled(page, Math.round(hidden / 2));
    same(half.first, top.first - half.y, 'on its way');
    for (const to of [Math.ceil(hidden), Math.ceil(hidden) + 200, top.most]) same((await scrolled(page, to)).last, 620 - SPACE, `scrolled to ${to}`);
    same((await scrolled(page, 0)).first, top.first, 'back at the top');

    // By hand: the wheel over the page, and a click on what was out of reach.
    const last = page.getByRole('button', { name: 'Collapse Menu' });
    await expect(last).not.toBeInViewport();
    await page.mouse.move(700, 300);
    await page.mouse.wheel(0, Math.ceil(hidden));
    await expect(last).toBeInViewport({ ratio: 1 });
    await last.click();
    await expect(page.locator('.cms-admin')).toHaveClass(/\bfolded\b/);
});

test('a page shorter than its menu is as long as the menu, with the footer at its end', async ({ page }) => {
    await inWindow(page, 1280, 620);
    await open(page, SHORT);
    const top = await scrolled(page, 0);
    expect(top.content).toBeLessThan(top.last);
    expect(top.last).toBeGreaterThan(620);
    const end = await scrolled(page, top.most);
    same(end.last, 620 - SPACE, 'the last entry');
    same(end.footer, 620, 'the footer');

    await scrolled(page, 0);
    const last = page.getByRole('button', { name: 'Collapse Menu' });
    await expect(last).not.toBeInViewport();
    await page.mouse.move(700, 300);
    await page.mouse.wheel(0, 10_000);
    await expect(last).toBeInViewport({ ratio: 1 });
});

test('a menu that fits the window never moves', async ({ page }) => {
    await inWindow(page, 1280, 900);
    await open(page, LONG);
    const top = await scrolled(page, 0);
    same(top.first, 32 + SPACE, 'under the bar');
    expect(top.last).toBeLessThan(900);
    expect(top.most).toBeGreaterThan(300);
    for (const to of [5, 150, top.most]) {
        const { y, first } = await scrolled(page, to);
        expect(y).toBeGreaterThan(0);
        same(first, top.first, `scrolled to ${to}`);
    }

    await open(page, SHORT);
    const short = await scrolled(page, 0);
    same(short.first, top.first, 'on a short page');
    same(short.footer, 900, 'the footer');
});

/** The entry of the menu with these words under it, and what flies out of it. */
const entryWith = (page: Page, words: string) => {
    const entry = page.locator('#adminmenu > li').filter({ hasText: words });
    return { entry, flyout: entry.locator('.wp-submenu') };
};

test('what flies out of an entry at the end of the window is within the window', async ({ page }) => {
    await inWindow(page, 1280, 900);
    const { entry: printers, flyout } = entryWith(page, 'Print Jobs');
    const own = printers.getByRole('link', { name: 'Printers', exact: true });
    const links = flyout.getByRole('link');
    const leave = async () => {
        await page.evaluate(() => (document.activeElement as HTMLElement).blur());
        await page.locator('#wpbody-content').hover({ position: { x: 300, y: 300 } });
        await expect(flyout).toBeHidden();
    };
    // The menu as it is, folded by a narrow window, and folded by its button. Each by the pointer and by the keyboard, on a page
    // where nothing was opened before.
    for (const how of ['open', 'narrow', 'folded']) {
        const width = how === 'narrow' ? 900 : 1280;
        await page.setViewportSize({ width, height: 900 });
        if (how === 'folded') await page.getByRole('button', { name: 'Collapse Menu' }).click();
        for (const by of ['pointer', 'keyboard']) {
            const when = `${how}, by the ${by}`;
            await page.setViewportSize({ width, height: 900 });
            await open(page, LONG);
            // The window ends right under the entry.
            const at = (await printers.boundingBox())!;
            const height = Math.ceil(at.y + at.height) + 2;
            await page.setViewportSize({ width, height });
            const within = async () => {
                await expect(links).toHaveText(['All Printers', 'Print Jobs']);
                for (const link of await links.all()) await expect(link, when).toBeInViewport({ ratio: 1 });
                // Beside its entry still: the pointer gets from one to the other without leaving both.
                const box = (await flyout.boundingBox())!;
                same(box.y + box.height, height, when);
                expect(box.y, when).toBeLessThanOrEqual(at.y);
            };
            await leave();
            await (by === 'pointer' ? own.hover() : own.focus());
            await within();
            await (by === 'pointer' ? links.last().hover() : links.last().focus());
            await within();
            expect(await page.evaluate(() => window.scrollY), when).toBe(0);

            // With room below its entry it stands where it always did: another's, and its own once there is some.
            for (const words of ['Reminders', 'Print Jobs']) {
                if (words === 'Print Jobs') await page.setViewportSize({ width, height: 900 });
                const one = entryWith(page, words);
                await leave();
                await one.entry.hover();
                same((await one.flyout.boundingBox())!.y, (await one.entry.boundingBox())!.y - 1, `${when}, ${words}`);
            }
        }
    }
});

test('what is longer than the window flies out right under the bar', async ({ page }) => {
    await inWindow(page, 1280, 620);
    const { entry, flyout } = entryWith(page, 'Reminders');
    await flyout.evaluate((list) => (list.style.paddingBottom = '700px'));
    await entry.hover();
    same((await flyout.boundingBox())!.y, 32);
});

test('what flew out of an entry stands right under it once its section is open', async ({ page }) => {
    await inWindow(page, 1280, 900);
    const { entry, flyout } = entryWith(page, 'Print Jobs');
    const own = entry.getByRole('link', { name: 'Printers', exact: true });
    const at = (await own.boundingBox())!;
    await page.setViewportSize({ width: 1280, height: Math.ceil(at.y + at.height) + 2 });
    await own.hover();
    expect((await flyout.boundingBox())!.y, 'moved up, beside its entry').toBeLessThan(at.y - 10);

    await flyout.getByRole('link', { name: 'Print Jobs' }).click();
    await expect(page.getByRole('heading', { name: 'Print Jobs', level: 1 })).toBeVisible();
    await expect(entry).toHaveClass(/wp-has-current-submenu/);
    const above = (await own.boundingBox())!;
    same((await flyout.boundingBox())!.y, above.y + above.height);
});
