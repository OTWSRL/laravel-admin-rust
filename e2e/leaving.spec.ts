import { expect, test, type Page } from '@playwright/test';
import { createServer, request, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { DatabaseSync } from 'node:sqlite';
import { PASSWORD } from '../playwright.config';
import { savedMeanwhile } from './meanwhile';

/**
 * Forms that the application answers without reading them: "Log Out", and whatever is sent once the session is over
 * (away.spec.ts has what the page does then). A
 * browser sends such a form a moment after the headers in front of it. Where the application is through before that and
 * closes the connection, Chromium has the answer all the same, and Safari has none and stays where it is. It is a race,
 * so each of these is done several times (see playwright.config.ts for running Firefox and WebKit). And forms that get no
 * answer at all, further down, those whose answer is that they took too long, and those that come back to a page whose record is
 * another one by then.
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

test('a form that is sent once the session is over is told so and stays, each time', async ({ page, baseURL }) => {
    page.on('dialog', (dialog) => void dialog.accept());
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
        await expect(page.getByRole('alert')).toContainText('You are signed out, so nothing was saved.');
        await expect(page).toHaveURL('/admin/printers/new');
        await expect(page.getByLabel('Name')).toHaveValue('Nobody adds this');
        // Whatever only opens a page leads there as ever.
        await page.getByRole('link', { name: 'All Printers' }).first().click();
        await expect(page).toHaveURL('/admin/login');
    }
});

/**
 * The site behind a line that can fail: what is asked of it goes to the application as it is, and its answer comes back.
 * Of a form that `fails` names, the application's answer is dropped with the connection, after `after` milliseconds: it was
 * read and done, and the browser is never told. What `unread` names never comes to the application. The page that `slow`
 * names comes after three seconds, and what `empty` names is no page: the browser stays where it is, as it does for a file
 * that it keeps. What `told` names never comes to the application either, and is answered with `status` and `body`.
 */
const working = { fails: '', unread: '', after: 0, slow: '', empty: '', told: '', status: 0, body: '' };
const line = { ...working };
let site: Server;
let at: string;

test.beforeAll(async ({ baseURL }) => {
    site = createServer((asked, answers) => {
        const { method, url = '', headers } = asked;
        if (url === line.empty) return void answers.writeHead(204).end();
        if (`${method} ${url}` === line.unread) return void asked.socket.destroy();
        if (`${method} ${url}` === line.told) {
            // Read to its end first, as a server does that took its time over it.
            asked.resume().on('end', () => {
                const type = line.body.startsWith('{') ? 'application/json' : 'text/html';
                answers.writeHead(line.status, { 'Content-Type': type }).end(line.body);
            });
            return;
        }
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

const NOTHING = 'This took too long and was given up. Nothing was changed: send it again.';
const LOOK = "This took too long to be answered. It can't be told whether it was done: look before you send it again.";

/** What the application says of a change that ran into a limit (src/stays.rs, and tests/stays.rs for what it says when). */
const late = (message: string, nothing_changed = true) => JSON.stringify({ message, nothing_changed });

/** All that is said to be wrong on the page. */
const words = (page: Page) => page.getByRole('alert').locator('p');

test('a form that took too long says so, keeps what was typed and can be sent again', async ({ page }) => {
    const errors = thrown(page);
    await signIn(page, at);
    await page.goto(`${at}/admin/printers/new`);
    const name = `Late ${Date.now().toString(36)}`;
    await page.getByLabel('Name').fill(name);
    await page.getByLabel('Your password').fill('not the password');
    const add = page.getByRole('button', { name: 'Add Printer' });
    await add.click();
    // What was wrong with it before is no word on what is sent now.
    const wrong = page.getByText("That isn't your password.");
    await expect(wrong).toBeVisible();
    await page.getByLabel('Your password').fill(PASSWORD);
    Object.assign(line, { told: 'POST /admin/printers', status: 504, body: late(NOTHING) });
    await add.click();
    const says = words(page);
    await expect(says).toHaveText([NOTHING]);
    await expect(says).toBeInViewport();
    await expect(wrong).toHaveCount(0);
    await expect(page).toHaveURL(`${at}/admin/printers/new`);
    await expect(page.getByLabel('Name')).toHaveValue(name);
    await expect(page.getByLabel('Your password')).toHaveValue('');
    await expect(add).toBeEnabled();

    // One line says the last of it.
    Object.assign(line, working, { unread: 'POST /admin/printers' });
    await page.getByLabel('Your password').fill(PASSWORD);
    await add.click();
    await expect(says).toHaveText([LOST]);
    Object.assign(line, working, { told: 'POST /admin/printers', status: 503, body: late(LOOK, false) });
    await page.getByLabel('Your password').fill(PASSWORD);
    await add.click();
    await expect(says).toHaveText([LOOK]);

    line.told = '';
    await page.getByLabel('Your password').fill(PASSWORD);
    await add.click();
    await expect(page.getByRole('row').filter({ hasText: name })).toHaveCount(1);
    await expect(says).toHaveCount(0);
    expect(errors).toEqual([]);
});

test('a profile that the database keeps from being saved says so, and is saved once it is sent again', async ({ page, browserName }) => {
    const isSqlite = (process.env.E2E_DATABASE ?? 'sqlite') === 'sqlite';
    test.skip(!isSqlite || browserName !== 'chromium', "SQLite's one writer is held here, and what an engine does with the answer is shown above");
    await signIn(page);
    await page.goto('/admin/profile');
    const name = page.getByLabel('Name');
    const was = await name.inputValue();
    await name.fill(`${was} the Late`);
    const update = page.getByRole('button', { name: 'Update Profile' });
    // The change waits for as long as a connection does, five seconds, and the session is written after that.
    const other = new DatabaseSync('e2e/.run/storage/app/e2e.sqlite');
    other.exec('BEGIN IMMEDIATE');
    const answered = () => page.waitForResponse((response) => response.request().method() === 'PUT');
    const lets_go = setTimeout(() => other.exec('ROLLBACK'), 7_000);
    try {
        const answer = answered();
        await update.click();
        expect((await answer).status()).toBe(500);
        await expect(words(page)).toHaveText([NOTHING]);
        await expect(name).toHaveValue(`${was} the Late`);
    } finally {
        clearTimeout(lets_go);
        other.close();
    }

    await update.click();
    await expect(page.getByRole('status')).toHaveText('Profile updated.');
    await expect(name).toHaveValue(`${was} the Late`);
    const back = answered();
    await name.fill(was);
    await update.click();
    await (await back).request().redirectedTo()?.response();
    await page.reload();
    await expect(name).toHaveValue(was);
});

test('what is ticked, a settings screen, a profile and a box say that they took too long as well', async ({ page }) => {
    const errors = thrown(page);
    await signIn(page, at);
    const says = words(page);
    await page.goto(`${at}/admin/shelves`);
    const name = shelf('Late');
    await page.getByLabel('Name (required)').fill(name);
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    const tick = page.getByRole('checkbox', { name: `Select ${name}` });
    await tick.check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    Object.assign(line, { told: 'POST /admin/shelves/bulk', status: 504, body: late(NOTHING) });
    await page.getByRole('button', { name: 'Apply' }).click();
    await expect(says).toHaveText([NOTHING]);
    await expect(tick).toBeChecked();

    await page.goto(`${at}/admin/settings/reminders`);
    const box = page.locator('.form-table').getByRole('checkbox').first();
    const was = await box.isChecked();
    await box.setChecked(!was);
    line.told = 'PUT /admin/settings/reminders';
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(says).toHaveText([NOTHING]);
    await expect(box).toBeChecked({ checked: !was });
    await expect(page.getByRole('button', { name: 'Save Changes' })).toBeEnabled();

    await page.goto(`${at}/admin/profile`);
    const mine = page.getByLabel('Name');
    await mine.fill('Ada the Late');
    line.told = 'PUT /admin/profile';
    await page.getByRole('button', { name: 'Update Profile' }).click();
    await expect(says).toHaveText([NOTHING]);
    await expect(mine).toHaveValue('Ada the Late');

    // A button says it in its box.
    await page.goto(`${at}/admin`);
    const weather = page.locator('.postbox', { has: page.getByRole('heading', { level: 2, name: 'Weather', exact: true }) });
    line.told = 'POST /admin/dashboard.boxes/weather';
    for (const [words, nothing] of [[NOTHING, true], [LOOK, false]] as const) {
        line.body = late(words, nothing);
        await weather.getByRole('button', { name: 'Late next time' }).click();
        await expect(weather.getByRole('alert')).toHaveText(words);
        await expect(says).toHaveCount(1);
    }
    expect(errors).toEqual([]);
});

test('a site that is not there for a while is no lost connection, and its other errors have their page', async ({ page }) => {
    const errors = thrown(page);
    await signIn(page, at);
    await page.goto(`${at}/admin/shelves`);
    const name = page.getByLabel('Name (required)');
    await name.fill('Kept in the form');
    const says = words(page);
    const add = page.getByRole('button', { name: 'Add Shelf' });
    // Of a proxy, of a network in front of it, and of the application's own while it is taken down.
    for (const status of [502, 503, 504, 520, 526]) {
        Object.assign(line, { told: 'POST /admin/shelves', status, body: `<h1>${status}</h1>` });
        await add.click();
        await expect(says).toHaveText(["The site can't answer just now. It can't be told whether that was done: look before you send it again."]);
        await expect(name).toHaveValue('Kept in the form');
        await expect(add).toBeEnabled();
    }
    line.told = 'GET /admin/packages';
    // The form is asked about, and it still stands where nothing comes.
    page.on('dialog', (dialog) => void dialog.accept());
    await page.getByRole('navigation', { name: 'Main menu' }).getByRole('link', { name: 'Packages', exact: true }).first().click();
    await expect(says).toHaveText(["The site can't answer just now. Try again."]);
    await expect(name).toHaveValue('Kept in the form');

    // Any other is shown as it was, over the page.
    Object.assign(line, { told: 'POST /admin/shelves', status: 500, body: '<h1>It broke</h1>' });
    await add.click();
    await expect(page.locator('dialog iframe').contentFrame().getByRole('heading')).toHaveText('It broke');
    await expect(says).toHaveCount(0);
    expect(errors).toEqual([]);
});

test('on a small screen the line leaves the button that is pressed again free', async ({ page }) => {
    await signIn(page, at);
    for (const width of [320, 390, 782, 1024]) {
        await page.setViewportSize({ width, height: 700 });
        for (const [path, sent, button] of [
            ['/admin/printers/new', 'POST /admin/printers', 'Add Printer'],
            ['/admin/settings/reminders', 'PUT /admin/settings/reminders', 'Save Changes'],
            ['/admin/profile', 'PUT /admin/profile', 'Update Profile'],
            ['/admin/shelves', 'POST /admin/shelves', 'Add Shelf'],
        ] as const) {
            // Off the menu: where it stood on the button of the last page a menu of this one may open under it.
            await page.mouse.move(0, 0);
            await page.goto(at + path);
            Object.assign(line, { told: sent, status: 504, body: late(LOOK, false) });
            const presses = page.getByRole('button', { name: button });
            await presses.click();
            await expect(words(page)).toHaveText([LOOK]);
            await expect(words(page)).toBeInViewport();
            const over = await presses.evaluate((pressed) => {
                const [one, other] = [pressed, document.querySelector('.lost .notice')!].map((it) => it.getBoundingClientRect());
                return Math.min(one!.right, other!.right) > Math.max(one!.left, other!.left) && Math.min(one!.bottom, other!.bottom) > Math.max(one!.top, other!.top);
            });
            expect.soft(over, `${path} at ${width}`).toBe(false);
            line.told = '';
        }
    }
});

test('the line is in sight wherever the page stands, on one shorter than its window and beside the editor', async ({ page }) => {
    await signIn(page, at);
    const says = words(page);
    const isTold = async (sent: string, button: string) => {
        Object.assign(line, { told: sent, status: 504, body: late(LOOK, false) });
        await page.getByRole('button', { name: button, exact: true }).click();
        await expect(says).toHaveText([LOOK]);
        await expect(says).toBeInViewport({ ratio: 1 });
    };
    const height = () => page.evaluate(() => document.documentElement.scrollHeight - innerHeight);

    await page.setViewportSize({ width: 1280, height: 2_400 });
    await page.goto(`${at}/admin/shelves`);
    await page.getByLabel('Name (required)').fill('Alone');
    const wrap = (await page.locator('.wrap').first().boundingBox())!;
    expect(wrap.y + wrap.height, 'this page ends far above the end of its window').toBeLessThan(2_000);
    await isTold('POST /admin/shelves', 'Add Shelf');

    // A long text scrolls inside the editor, and the page beside it.
    await page.setViewportSize({ width: 1280, height: 500 });
    await page.goto(`${at}/admin/notes/new`);
    const text = page.frameLocator('.tox-edit-area iframe').locator('body');
    await expect(text).toBeVisible();
    await page.getByLabel('Title').fill('A long one');
    await text.click();
    await page.keyboard.type('Word\n'.repeat(60));
    await expect.poll(() => text.evaluate((body) => body.scrollHeight > body.ownerDocument.defaultView!.innerHeight)).toBe(true);
    await isTold('POST /admin/notes', 'Save Draft');
    for (const top of [0, 200, await height()]) {
        await page.evaluate((top) => scrollTo(0, top), top);
        await expect(says).toBeInViewport({ ratio: 1 });
        await text.evaluate((body) => body.ownerDocument.defaultView!.scrollTo(0, 100_000));
        await expect(says).toBeInViewport({ ratio: 1 });
    }
});

/**
 * A form that comes back with what was wrong with it stays as it was typed, whatever somebody else saved meanwhile. It is held
 * back once it is sent as it should be, since it was drawn from what no longer stands. On a record's form what was typed is still
 * there then (meanwhile.spec.ts), and a settings screen is drawn anew.
 */
const WRONG = "That isn't your password.";
const STALE = 'was changed after this form was opened, so nothing was saved. The form shows it as it is now: make your change again.';
const stale = (page: Page) => page.getByRole('alert').filter({ hasText: 'was changed after this form was opened' });

test('a form that is refused stays as it was typed when somebody else saves its record meanwhile', async ({ page, browser, baseURL }) => {
    await signIn(page);
    const name = `Twice ${Date.now().toString(36)}`;
    await page.goto('/admin/printers/new');
    await page.getByLabel('Name').fill(name);
    await page.getByLabel('Your password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Add Printer' }).click();
    // The newest is on the last page, which is where a page past the end leads.
    await expect(page).toHaveURL('/admin/printers');
    await page.goto('/admin/printers?paged=99');
    await page.getByRole('link', { name: `Edit ${name}` }).click();
    await expect(page.getByLabel('Name')).toHaveValue(name);

    const context = await browser.newContext({ baseURL });
    const other = await context.newPage();
    await signIn(other);
    await other.goto(page.url());
    const theirs = async () => {
        await other.getByLabel('Name').fill(`${name}, theirs`);
        await other.getByLabel('Your password').fill(PASSWORD);
        await other.getByRole('button', { name: 'Update Printer' }).click();
        await expect(other.getByRole('status')).toHaveText('Printer updated.');
    };
    const saves = await savedMeanwhile(page, page.url(), theirs);

    await page.getByLabel('Name').fill(`${name}, mine`);
    await page.getByLabel('Your password').fill('not it');
    const update = page.getByRole('button', { name: 'Update Printer' });
    await update.click();
    await expect(page.getByText(WRONG)).toBeVisible();
    await expect(page.getByLabel('Your password')).toHaveValue('');
    await expect(page.getByLabel('Name')).toHaveValue(`${name}, mine`);

    // It holds what was typed over the record as it was, so it isn't saved over theirs.
    await page.getByLabel('Your password').fill(PASSWORD);
    await update.click();
    await expect(page.getByRole('alert').filter({ hasText: 'Somebody else saved this printer after you opened it' })).toBeVisible();
    await expect(page.getByLabel('Name')).toHaveValue(`${name}, mine`);
    await page.getByLabel('Your password').fill(PASSWORD);
    page.once('dialog', (dialog) => void dialog.accept());
    await update.click();
    await expect(page.getByRole('status')).toHaveText('Printer updated.');
    await expect(page.getByLabel('Name')).toHaveValue(`${name}, mine`);
    expect(saves()).toBe(3);
    await context.close();
});

test('a settings screen that is refused stays as it was typed when somebody else saved it meanwhile', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/settings/reminders');
    const other = await page.context().newPage();
    await other.goto(page.url());
    const reminds = (of: Page) => of.getByLabel('Remind about old drafts');
    const administrators = (of: Page) => of.getByRole('checkbox', { name: 'Administrator' });
    const [was, had] = [await reminds(page).isChecked(), await administrators(page).isChecked()];
    await reminds(page).setChecked(!was);

    await administrators(other).setChecked(!had);
    await other.getByLabel('Your password').fill(PASSWORD);
    await other.getByRole('button', { name: 'Save Changes' }).click();
    await expect(other.getByRole('status')).toBeVisible();

    const save = page.getByRole('button', { name: 'Save Changes' });
    for (const time of [1, 2]) {
        await page.getByLabel('Your password').fill(`wrong ${time}`);
        await save.click();
        await expect(page.getByText(WRONG)).toBeVisible();
        await expect(reminds(page)).toBeChecked({ checked: !was });
        await expect(administrators(page)).toBeChecked({ checked: had });
    }

    await page.getByLabel('Your password').fill(PASSWORD);
    await save.click();
    await expect(stale(page)).toHaveText(`Reminders ${STALE}`);
    await expect(reminds(page)).toBeChecked({ checked: was });
    await expect(administrators(page)).toBeChecked({ checked: !had });
});
