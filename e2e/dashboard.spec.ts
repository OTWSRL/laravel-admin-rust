import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/**
 * The boxes that the example site's packages have on the Dashboard: one that says how much was printed, and the weather,
 * whose service may be late or gone. The page is there before them, and each of them as soon as it has something to say.
 */

async function signIn(page: Page, email: string) {
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

const CANT = "This part of the page can't be shown right now. Reload the page in a minute.";

const box = (page: Page, title: string) => page.locator('.postbox', { has: page.getByRole('heading', { level: 2, name: title, exact: true }) });

/** Has the weather's service behave so the next time it is asked. */
async function nextTime(page: Page, how: 'Late' | 'Gone', said: string) {
    await box(page, 'Weather').getByRole('button', { name: `${how} next time` }).click();
    await expect(box(page, 'Weather').getByText(said)).toBeVisible();
}

test('each box says what it is there for, and leads there', async ({ page }) => {
    const heard: string[] = [];
    page.on('pageerror', (error) => heard.push(String(error)));
    page.on('console', (message) => {
        if (message.type() === 'error') heard.push(message.text());
    });
    await signIn(page, 'admin@example.test');
    const printing = box(page, 'Printing');
    await expect(printing.getByRole('listitem')).toHaveText([/^\d+ printed pages?$/, /^\d+ printers?$/]);
    await expect(box(page, 'Weather').getByText('Sunny, 21 °C.')).toBeVisible();
    // What wants attention has a red mark.
    const warns = box(page, 'Weather').getByRole('listitem').filter({ hasText: 'Storm on Sunday' });
    await expect(warns.locator('svg')).toHaveCSS('color', 'rgb(214, 54, 56)');
    await expect(printing.locator('svg').first()).toHaveCSS('color', 'rgb(100, 105, 112)');
    await expect(warns.getByRole('link', { name: 'Storm on Sunday' })).toHaveAttribute('href', '/');
    await printing.getByRole('link', { name: /printed pages?$/ }).click();
    await expect(page).toHaveURL('/admin/print-jobs');

    // Back on the page they are asked for once more, and so they are by a click on the item of the page itself.
    await page.goBack();
    await expect(printing.getByRole('listitem')).toHaveCount(2);
    const again = page.waitForResponse((answer) => answer.url().endsWith('/dashboard.boxes'));
    await page.getByRole('navigation', { name: 'Main menu' }).getByRole('link', { name: 'Dashboard' }).click();
    expect((await again).status()).toBe(200);
    await expect(printing.getByRole('listitem')).toHaveCount(2);
    expect(heard).toEqual([]);
});

test('a box that is late keeps neither the page nor another box waiting', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await nextTime(page, 'Late', 'The next report will be late.');
    await page.reload();
    await expect(box(page, 'Printing').getByRole('listitem')).toHaveCount(2);
    // At that moment, and not after a wait of the test's.
    await expect(box(page, 'Weather').getByText('Loading…')).toBeVisible({ timeout: 1 });
    await expect(box(page, 'Weather').getByText('Sunny, 21 °C.')).toBeVisible();
});

test('a box that fails says so in its place, and has its buttons again the next time', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await nextTime(page, 'Gone', 'There will be no next report.');
    await page.reload();
    await expect(box(page, 'Weather').getByText(CANT)).toBeVisible();
    await expect(box(page, 'Printing').getByRole('listitem')).toHaveCount(2);
    await page.reload();
    await expect(box(page, 'Weather').getByText('Sunny, 21 °C.')).toBeVisible();
});

test('when nothing is answered at all, each box says so and the page stands', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await page.route('**/admin/dashboard.boxes', (route) => route.abort());
    await page.reload();
    await expect(page.getByText(CANT)).toHaveCount(2);
    await expect(page.getByText('Welcome, Ada Admin')).toBeVisible();
});

test('an entry that leads nowhere stands as one that is a link does', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    // As it is answered to somebody who may see what was printed, and may not set up printers.
    await page.route('**/admin/dashboard.boxes', async (route) => {
        const response = await route.fetch();
        await route.fulfill({ response, body: (await response.text()).replace(/"href":"[^"]*\/printers",?/, '') });
    });
    await page.reload();
    const printing = box(page, 'Printing');
    await expect(printing.getByRole('listitem')).toHaveCount(2);
    await expect(printing.getByRole('link')).toHaveCount(1);
    const [link, words] = await printing.getByRole('listitem').evaluateAll((entries) =>
        entries.map((entry) => {
            const text = document.createRange();
            text.selectNodeContents(entry.firstElementChild!.lastChild!);
            const [icon, said] = [entry.querySelector('svg')!.getBoundingClientRect(), text.getBoundingClientRect()];

            return { gap: said.left - icon.right, lower: said.top + said.height / 2 - icon.top - icon.height / 2 };
        }),
    );
    expect(words!.gap).toBeCloseTo(link!.gap, 1);
    expect(words!.lower).toBeCloseTo(link!.lower, 1);
});

test('a person has the boxes of what they may see', async ({ page }) => {
    await signIn(page, 'dev@example.test');
    await expect(box(page, 'Weather').getByText('Sunny, 21 °C.')).toBeVisible();
    await expect(box(page, 'Printing')).toHaveCount(0);
});

test('what was done on the page before is said on the Dashboard, once', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await page.goto('/admin/floor-plan');
    await page.getByLabel('Name', { exact: true }).fill('Cleo');
    await page.getByLabel('Desk', { exact: true }).fill('6');
    // The package's route sends its reader back to the floor plan. They go to the Dashboard instead.
    await page.locator('#wpbody-content form[method="post"]').evaluate(async (form: HTMLFormElement) => {
        await fetch(form.action, { method: 'POST', body: new URLSearchParams(new FormData(form) as never), redirect: 'manual' });
    });
    await page.goto('/admin');
    await expect(page.getByRole('status').filter({ hasText: 'Cleo has desk 6.' })).toBeVisible();
    // The boxes are asked for beside it, and take it from nobody.
    await expect(box(page, 'Weather').getByText('Sunny, 21 °C.')).toBeVisible();
    await expect(page.getByText('Cleo has desk 6.')).toBeVisible();
    await page.reload();
    await expect(box(page, 'Weather').getByText('Sunny, 21 °C.')).toBeVisible();
    await expect(page.getByText('Cleo has desk 6.')).toHaveCount(0);
});

test('the boxes stand beside each other where there is room, and under each other on a phone', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    const places = async () => {
        await expect(box(page, 'Weather').getByText('Sunny, 21 °C.')).toBeVisible();
        const [printing, weather] = await Promise.all([box(page, 'Printing').boundingBox(), box(page, 'Weather').boundingBox()]);

        return { printing: printing!, weather: weather! };
    };
    const wide = await places();
    expect(wide.weather.x).toBeGreaterThan(wide.printing.x + wide.printing.width - 1);
    await page.setViewportSize({ width: 390, height: 800 });
    const narrow = await places();
    expect(narrow.weather.x).toBe(narrow.printing.x);
    expect(narrow.weather.y).toBeGreaterThan(narrow.printing.y);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

/** The site behind a proxy that hands on what the boxes answer only once `until` has come. */
async function late(baseURL: string, until: Promise<void>) {
    const { hostname, port } = new URL(baseURL);
    let asked = 0;
    const proxy = http.createServer((request, response) => {
        const { method, headers, url: path } = request;
        const on = http.request({ hostname, port, method, path, headers }, async (answer) => {
            if (path === '/admin/dashboard.boxes') {
                asked += 1;
                await until;
            }
            response.writeHead(answer.statusCode!, answer.rawHeaders);
            answer.pipe(response);
        });
        on.on('error', () => response.destroy());
        request.pipe(on);
    });
    await new Promise<void>((listens) => proxy.listen(0, '127.0.0.1', listens));

    return {
        origin: `http://127.0.0.1:${(proxy.address() as AddressInfo).port}`,
        asked: () => asked,
        close: () => {
            proxy.closeAllConnections();

            return new Promise((closed) => proxy.close(closed));
        },
    };
}

test('boxes that answer late give the browser no session back', async ({ page, context, baseURL }) => {
    let comes = () => undefined as void;
    const until = new Promise<void>((resolve) => (comes = resolve));
    const proxy = await late(baseURL!, until);
    try {
        await page.goto(`${proxy.origin}/admin/login`);
        await page.getByLabel('Email Address').fill('admin@example.test');
        await page.getByLabel('Password').fill(PASSWORD);
        await page.getByLabel('Remember Me').check();
        await page.getByRole('button', { name: 'Log In' }).click();
        await expect.poll(proxy.asked).toBe(1);

        // The browser comes back another day, and what the boxes answered is still on its way to it.
        const remembered = (await context.cookies()).filter((cookie) => cookie.name.startsWith('remember_'));
        expect(remembered).toHaveLength(1);
        await context.clearCookies();
        await context.addCookies(remembered);
        comes();
        await expect(box(page, 'Printing').getByRole('listitem')).toHaveCount(2);
        expect((await context.cookies()).map((cookie) => cookie.name)).toEqual(remembered.map((cookie) => cookie.name));

        // So it is a session that never typed the password.
        await page.goto(`${proxy.origin}/admin/users/new`);
        await expect(page).toHaveURL(`${proxy.origin}/admin/confirm`);
    } finally {
        comes();
        await proxy.close();
    }
});
