import { expect, test, type Page } from '@playwright/test';
import { createServer, request, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { PASSWORD } from '../playwright.config';

/**
 * Forms that the application answers without reading them: "Log Out", and whatever is sent once the session is over. A
 * browser sends such a form a moment after the headers in front of it. Where the application is through before that and
 * closes the connection, Chromium has the answer all the same, and Safari has none and stays where it is. It is a race,
 * so each of these is done several times (see playwright.config.ts for running Firefox and WebKit). And forms that get no
 * answer at all, further down.
 */

const TIMES = 6;

async function signIn(page: Page, site = '') {
    await page.goto(`${site}/admin`);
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

/**
 * The site behind a line that can fail: what is asked of it goes to the application as it is, and its answer comes back.
 * Of a form that `fails` names, the application's answer is dropped with the connection, after `after` milliseconds: it was
 * read and done, and the browser is never told. What `unread` names never comes to the application. The page that `slow`
 * names comes after three seconds, and what `empty` names is no page: the browser stays where it is, as it does for a file
 * that it keeps.
 */
const working = { fails: '', unread: '', after: 0, slow: '', empty: '' };
const line = { ...working };
let site: Server;
let at: string;

test.beforeAll(async ({ baseURL }) => {
    site = createServer((asked, answers) => {
        const { method, url = '', headers } = asked;
        if (url === line.empty) return void answers.writeHead(204).end();
        if (`${method} ${url}` === line.unread) return void asked.socket.destroy();
        const passed = request(new URL(url, baseURL), { method, headers }, (answer) => {
            const isLost = `${method} ${url}` === line.fails;
            const waits = isLost ? line.after : url === line.slow ? 3_000 : 0;
            setTimeout(() => {
                if (isLost) return void asked.socket.destroy();
                answers.writeHead(answer.statusCode!, answer.headers);
                answer.pipe(answers);
            }, waits);
        });
        passed.on('error', () => asked.socket.destroy());
        asked.pipe(passed);
    });
    await new Promise<void>((listens) => site.listen(0, '127.0.0.1', listens));
    at = `http://127.0.0.1:${(site.address() as AddressInfo).port}`;
});
test.beforeEach(() => void Object.assign(line, working));
test.afterAll(() => {
    site.closeAllConnections();
    site.close();
});

const LOST = "The connection was lost. It can't be told whether that was done: look before you send it again.";
const said = (page: Page) => page.getByRole('alert').getByText('The connection was lost');

/** Whatever the page throws without catching it. */
function thrown(page: Page) {
    const errors: string[] = [];
    page.on('pageerror', (error) => errors.push(error.message));

    return errors;
}

/** A name no earlier run of these tests left behind: the shelves are kept while the server runs. */
const shelf = (name: string) => `${name} ${Date.now().toString(36)}`;

test('a form that gets no answer says so, keeps what was typed and can be sent again', async ({ page }) => {
    const errors = thrown(page);
    await signIn(page, at);
    await page.goto(`${at}/admin/shelves`);
    const name = shelf('Attic');
    await page.getByLabel('Name (required)').fill(name);
    const add = page.getByRole('button', { name: 'Add Shelf' });
    line.fails = 'POST /admin/shelves';
    await add.click();
    await expect(said(page)).toHaveText(LOST);
    await expect(said(page)).toBeInViewport();
    await expect(page.getByLabel('Name (required)')).toHaveValue(name);
    await expect(add).toBeEnabled();
    // Lost again, it is said again.
    await page.getByRole('button', { name: 'Dismiss this notice.' }).click();
    await expect(said(page)).toBeHidden();
    await add.click();
    await expect(said(page)).toBeVisible();
    line.fails = '';
    await add.click();
    // The application had done it the first time.
    await expect(page.getByText('There is a shelf with that name already.')).toBeVisible();
    await expect(said(page)).toHaveCount(0);
    expect(errors).toEqual([]);
});

test('signing in, signing out, a link, what is ticked in a list and a settings screen say it as well', async ({ page }) => {
    const errors = thrown(page);
    await page.goto(`${at}/admin/login`);
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill('not the password');
    line.fails = 'POST /admin/login';
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(said(page)).toHaveText(LOST);
    await expect(page.getByLabel('Email Address')).toHaveValue('admin@example.test');
    line.fails = '';
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await expect(said(page)).toHaveCount(0);

    // A page that doesn't come has done nothing.
    line.fails = 'GET /admin/shelves';
    const list = page.getByRole('navigation', { name: 'Main menu' }).getByRole('link', { name: 'Shelves', exact: true }).first();
    await list.click();
    await expect(said(page)).toHaveText('The connection was lost. Try again.');
    line.fails = '';
    await list.click();

    const name = shelf('Ticked');
    await page.getByLabel('Name (required)').fill(name);
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    const tick = page.getByRole('checkbox', { name: `Select ${name}` });
    await tick.check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    line.fails = 'POST /admin/shelves/bulk';
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(said(page)).toHaveText(LOST);
    await expect(tick).toBeChecked();

    // A screen that a file draws has its form sent by the page.
    await page.goto(`${at}/admin/settings/reminders`);
    const box = page.locator('.form-table').getByRole('checkbox').first();
    const was = await box.isChecked();
    await box.setChecked(!was);
    line.fails = 'PUT /admin/settings/reminders';
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(said(page)).toHaveText(LOST);
    await expect(box).toBeChecked({ checked: !was });
    await expect(page.getByRole('button', { name: 'Save Changes' })).toBeEnabled();

    line.fails = 'POST /admin/logout';
    await page.getByRole('button', { name: /Howdy/ }).click();
    await page.getByRole('button', { name: 'Log Out' }).click();
    await expect(said(page)).toHaveText(LOST);
    line.fails = '';
    // The application heard of it.
    await page.goto(`${at}/admin`);
    await expect(page).toHaveURL(`${at}/admin/login`);
    expect(errors).toEqual([]);
});

test('a form with a box of another package keeps what was typed in the box as well', async ({ page }) => {
    const errors = thrown(page);
    await signIn(page, at);
    await page.goto(`${at}/admin/shelves`);
    const name = shelf('Locked');
    await page.getByLabel('Name (required)').fill(name);
    const box = page.getByRole('group', { name: 'Lock and key' });
    await box.getByLabel('Opens with').selectOption('A card');
    await box.getByLabel('Who has it').fill('Ada');
    const number = Date.now().toString(36).slice(-6);
    await box.getByLabel('Number of the card').fill(number);
    // It never comes to the application this time, so what is sent again is what gets stored: the words of the first time.
    line.unread = 'POST /admin/shelves';
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(said(page)).toHaveText(LOST);
    await expect(page.getByLabel('Name (required)')).toHaveValue(name);
    await expect(box.getByLabel('Opens with')).toHaveValue('card');
    await expect(box.getByLabel('Who has it')).toHaveValue('Ada');
    await expect(box.getByLabel('Number of the card')).toHaveValue(number);
    line.unread = '';
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(page.getByRole('row').filter({ hasText: name })).toContainText('Ada');
    await expect(said(page)).toHaveCount(0);
    expect(errors).toEqual([]);
});

test('a button in a box on the Dashboard says it in its box, and nothing else says it too', async ({ page }) => {
    const errors = thrown(page);
    await signIn(page, at);
    const weather = page.locator('.postbox', { has: page.getByRole('heading', { level: 2, name: 'Weather', exact: true }) });
    const late = weather.getByRole('button', { name: 'Late next time' });
    line.fails = 'POST /admin/dashboard.boxes/weather';
    await late.click();
    await expect(weather.getByRole('alert')).toHaveText("It can't be told whether that was done. Reload the page to see how it stands now.");
    await expect(late).toBeEnabled();
    await expect(said(page)).toHaveCount(0);
    line.fails = '';
    await late.click();
    await expect(weather.getByText('The next report will be late.')).toBeVisible();
    await expect(weather.getByRole('alert')).toHaveCount(0);
    expect(errors).toEqual([]);
});

/** Sends the form of a new shelf, whose answer is lost after so many milliseconds, and leaves for the page `to` meanwhile. */
async function leave(page: Page, after: number, to: string) {
    await signIn(page, at);
    await page.goto(`${at}/admin/shelves`);
    await page.getByLabel('Name (required)').fill(shelf('Left'));
    // What is said is written down where the next page can read it, however short the time it stands.
    await page.evaluate(() => {
        new MutationObserver(() => {
            const says = [...document.querySelectorAll('[role=alert]')].map((one) => one.textContent).join('');
            if (says) sessionStorage.setItem('said', says);
        }).observe(document.body, { childList: true, subtree: true });
    });
    Object.assign(line, { fails: 'POST /admin/shelves', after });
    const sent = page.waitForRequest((asked) => asked.method() === 'POST');
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    await sent;
    await page.evaluate((address) => void setTimeout(() => window.location.assign(address)), to);
}
const written = (page: Page) => page.evaluate(() => sessionStorage.getItem('said'));

test('whoever leaves the page while a form is on its way is told nothing', async ({ page }) => {
    // Some browsers end the form as soon as the next page is asked for, and that one takes three seconds to come.
    line.slow = '/admin/packages';
    await leave(page, 60_000, '/admin/packages');
    await page.waitForURL(`${at}/admin/packages`);
    expect(await written(page)).toBeNull();
});

test('whoever stays after all is told, a little later', async ({ page, browserName }) => {
    test.skip(browserName === 'firefox', 'Firefox gives the form up there, and tells the page nothing of it.');
    line.empty = '/admin/packages';
    await leave(page, 1_000, '/admin/packages');
    await page.waitForTimeout(5_000);
    expect(await written(page)).toBeNull();
    // Playwright looks at nothing on a page that it takes for one that is being left.
    await expect.poll(() => written(page)).toContain(LOST);
});
