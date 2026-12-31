import { expect, test, type Page } from '@playwright/test';
import { createServer, request } from 'node:http';
import type { AddressInfo } from 'node:net';
import { PASSWORD } from '../playwright.config';
import { editorStands } from './still';

/**
 * A form that is sent when nobody is let in with it any more: the session is over. The page stays as it is, with what was
 * typed, says what comes first, and the same press goes through after it. A code that is asked for is in extensions.spec.ts.
 * The answer comes before anybody read the form, which is a race in some engines (see playwright.config.ts for running Firefox
 * and WebKit).
 */

const SIGNED_OUT = 'You are signed out, so nothing was saved. Sign in again in another tab, then press the button here once more.';

/** Names no other engine's run left behind: the records are kept while the server runs. */
const run = Date.now().toString(36);

const words = (page: Page) => page.getByLabel('Words');
const said = (page: Page) => page.locator('.lost').getByRole('alert');
const heading = (page: Page, name: string) => page.getByRole('heading', { name, level: 1 });

async function signIn(page: Page, email = 'admin@example.test') {
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(heading(page, 'Dashboard')).toBeVisible();
}

/** The form of a door sign of the test's own. */
async function sign(page: Page, name: string, site = '') {
    await page.goto(`${site}/admin`);
    await signIn(page);
    await page.goto(`${site}/admin/signs/new`);
    await page.getByRole('textbox', { name: 'Room' }).fill(`${name} ${run}`);
    await words(page).fill('Knock first.');
    await editorStands(page);
    await page.getByRole('button', { name: 'Add Sign' }).click();
    await expect(page.locator('.notice-success')).toHaveText('Sign added.');
    await page.getByRole('navigation', { name: 'Main menu' }).getByRole('link', { name: 'Signs', exact: true }).first().click();
    await page.getByRole('link', { name: `Edit ${name} ${run}`, exact: true }).click();
    await expect(words(page)).toHaveValue('Knock first.');
    await editorStands(page);
}

/** As the person does it themselves, in another tab. The first one hears nothing of it. */
async function signsOutElsewhere(page: Page) {
    const other = await page.context().newPage();
    await other.goto('/admin');
    await other.getByRole('button', { name: /Howdy/ }).click();
    await other.getByRole('button', { name: 'Log Out' }).click();
    await expect(other).toHaveURL('/admin/login');
    await other.close();
}

/** The link in the line that says it, in a tab of its own: the page it stands on goes nowhere. */
async function signsInFromTheLink(page: Page) {
    const [other] = await Promise.all([page.waitForEvent('popup', { timeout: 20_000 }), said(page).getByRole('link', { name: 'Sign in' }).click()]);
    await expect(other).toHaveURL(/\/admin\/login$/);
    await signIn(other);
    await other.close();
}

const update = (page: Page) => page.getByRole('button', { name: 'Update Sign' });

test('a form that is sent once the session is over keeps what was typed, and goes through after signing in in another tab', async ({ page }) => {
    const problems: string[] = [];
    page.on('pageerror', (error) => problems.push(String(error)));
    await sign(page, 'Ended');
    const form = page.url();
    await words(page).fill('Knock twice.');
    await signsOutElsewhere(page);
    // Again and again: nobody has signed in yet.
    for (let time = 0; time < 3; time++) {
        const answer = page.waitForResponse((response) => response.request().method() === 'PUT');
        await update(page).click();
        expect((await answer).status()).toBe(401);
        await expect(said(page)).toContainText(SIGNED_OUT);
        await expect(page).toHaveURL(form);
        await expect(words(page)).toHaveValue('Knock twice.');
        await expect(update(page)).toBeEnabled();
    }

    await signsInFromTheLink(page);
    await update(page).click();
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
    await expect(said(page)).toHaveCount(0);
    await page.reload();
    await expect(words(page)).toHaveValue('Knock twice.');
    expect(problems).toEqual([]);
});

test('what was said of the last save goes when the next one comes to nothing', async ({ page }) => {
    await sign(page, 'Said');
    await words(page).fill('Knock twice.');
    await update(page).click();
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
    await signsOutElsewhere(page);

    await words(page).fill('Knock three times.');
    await update(page).click();
    await expect(said(page)).toContainText(SIGNED_OUT);
    await expect(page.locator('.notice-success')).toHaveCount(0);

    await signsInFromTheLink(page);
    await update(page).click();
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
    await expect(said(page)).toHaveCount(0);
});

test('a browser that is found out by the token of its session keeps what was typed as well', async ({ page, baseURL }) => {
    // As one that doesn't say where a request comes from, which none does on a site without https. The session's token
    // says it then.
    const seen: string[] = [];
    const site = createServer((asked, answers) => {
        const headers = Object.fromEntries(Object.entries(asked.headers).filter(([name]) => !name.startsWith('sec-fetch') && name !== 'origin'));
        const passed = request(new URL(asked.url!, baseURL), { method: asked.method, headers }, (answer) => {
            if (asked.method === 'PUT') seen.push(`${answer.statusCode} ${answer.headers['x-csrf-error'] ?? ''}`.trim());
            answers.writeHead(answer.statusCode!, answer.headers);
            answer.pipe(answers);
        });
        passed.on('error', () => asked.socket.destroy());
        asked.pipe(passed);
    });
    await new Promise<void>((listens) => site.listen(0, '127.0.0.1', listens));
    await sign(page, 'Token', `http://127.0.0.1:${(site.address() as AddressInfo).port}`);
    await words(page).fill('Knock twice.');
    await page.context().clearCookies();
    await update(page).click();
    await expect(said(page)).toContainText(SIGNED_OUT);
    await expect(words(page)).toHaveValue('Knock twice.');
    expect(seen).toEqual(['403 token-mismatch']);

    await signsInFromTheLink(page);
    await update(page).click();
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
    expect(seen).toEqual(['403 token-mismatch', '303']);
    site.closeAllConnections();
    site.close();
});

test('a long text that is sent once the session is over is still there, however long it is', async ({ page, browserName }) => {
    await sign(page, 'Long');
    await signsOutElsewhere(page);
    // Nobody reads it. The largest doesn't fit into what lies between a browser and the site: the answer comes while it is on its
    // way, and Firefox and Safari may lose it with the connection. They say that then, and what was typed is there as well.
    const mayBeLost = (kilobytes: number) => kilobytes > 500 && browserName !== 'chromium';
    // No text of a door sign is as long as that, so it goes with blanks behind it.
    await page.evaluate(() => {
        const sends = XMLHttpRequest.prototype.send;
        XMLHttpRequest.prototype.send = function (body) {
            sends.call(this, typeof body === 'string' ? body + ' '.repeat(Number(document.body.dataset.more)) : body);
        };
    });
    for (const kilobytes of [100, 500, 1_500]) {
        await page.evaluate((more) => void (document.body.dataset.more = String(more)), kilobytes * 1_000);
        await words(page).fill(`Knock ${kilobytes} times.`);
        const sent = page.waitForRequest((request) => request.method() === 'PUT');
        await update(page).click();
        await sent;
        const told = mayBeLost(kilobytes) ? /You are signed out, so nothing was saved|The connection was lost/ : SIGNED_OUT;
        await expect(said(page), `${kilobytes} kB`).toContainText(told);
        await expect(words(page)).toHaveValue(`Knock ${kilobytes} times.`);
        await page.getByRole('button', { name: 'Dismiss this notice.' }).click();
        await expect(said(page)).toHaveCount(0);
    }
    await page.evaluate(() => void (document.body.dataset.more = '0'));
    await words(page).fill('Knock at length.');
    await update(page).click();
    await signsInFromTheLink(page);
    await update(page).click();
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
});

test('an answer that is cut off behind its headers says it all the same', async ({ page }) => {
    await sign(page, 'Cut off');
    await signsOutElsewhere(page);
    await page.route('**/admin/signs/*/edit', async (route) => {
        if (route.request().method() !== 'PUT') return void (await route.continue());
        await route.fulfill({ response: await route.fetch({ maxRedirects: 0 }), body: '' });
    });
    await words(page).fill('Knock twice.');
    await update(page).click();
    await expect(said(page)).toContainText(SIGNED_OUT);
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await expect(words(page)).toHaveValue('Knock twice.');
    // Whatever stands in front of the site asks for a name in words of its own.
    await page.route('**/admin/signs/*/edit', (route) => route.fulfill({ status: 401, contentType: 'text/html', body: '<p>Who are you?</p>' }));
    await update(page).click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await expect(said(page)).toHaveCount(0);
});

test('a page that was opened before an update is sent to sign in: its script would show the answer in a box', async ({ page }) => {
    await sign(page, 'Older');
    await signsOutElsewhere(page);
    await page.route('**/admin/signs/*/edit', async (route) => {
        if (route.request().method() !== 'PUT') return void (await route.continue());
        await route.continue({ headers: { ...route.request().headers(), 'x-inertia-version': 'of-the-release-before' } });
    });
    await update(page).click();
    await expect(page).toHaveURL('/admin/login');
});

test('what lies behind a page that stays is not drawn for whoever isn’t signed in', async ({ page, context }) => {
    await page.goto('/admin');
    await page.getByLabel('Remember Me').check();
    await signIn(page);
    // Once a password was typed a step back may ask the server in any case. Whoever is only remembered typed none.
    const remembered = (await context.cookies()).filter(({ name }) => name.startsWith('remember_'));
    await context.clearCookies();
    await context.addCookies(remembered);
    await page.goto('/admin');
    const menu = page.getByRole('navigation', { name: 'Main menu' });
    const list = page.locator('.wp-list-table');
    // All of it in one document, whose history the browser hands back without asking anybody.
    await menu.getByRole('link', { name: 'Accounts', exact: true }).first().click();
    await expect(list).toContainText('Ada Admin');
    await menu.getByRole('link', { name: 'Tasks', exact: true }).first().click();
    await expect(heading(page, 'Tasks')).toBeVisible();
    await page.getByRole('link', { name: 'Add Task' }).first().click();
    await expect(heading(page, 'Add Task')).toBeVisible();
    await context.clearCookies();

    // Before anybody was told, a step back is drawn from what the browser holds.
    const asked: string[] = [];
    page.on('request', (request) => void asked.push(new URL(request.url()).pathname));
    await page.evaluate(() => history.go(-2));
    await expect(list).toContainText('Ada Admin');
    await page.evaluate(() => history.go(2));
    await expect(heading(page, 'Add Task')).toBeVisible();
    expect(asked.filter((path) => path.startsWith('/admin'))).toEqual([]);

    await page.getByLabel('Title').fill('Nobody adds this');
    await page.getByRole('button', { name: 'Add Task' }).click();
    await expect(said(page)).toContainText(SIGNED_OUT);
    // From here on nothing of it can be read, even where the site doesn't answer.
    page.on('dialog', (dialog) => void dialog.accept());
    await page.route('**/admin/accounts', (route) => route.abort());
    await page.evaluate(() => history.go(-2));
    await expect.poll(() => asked).toContain('/admin/accounts');
    await expect(page.locator('body')).not.toContainText('ada@example.test');
    await expect(list).toHaveCount(0);
    await page.unroute('**/admin/accounts');
    await page.goto('/admin/tasks');
    await expect(page).toHaveURL('/admin/login');
});

test('what a card shows more goes when its page stays, and the words are still there once somebody signed in', async ({ page, context }) => {
    await page.goto('/admin');
    await signIn(page);
    const name = `Ended ${run}`;
    await page.goto('/admin/printers/new');
    await page.getByLabel('Name').fill(name);
    await page.getByLabel('Connected by').selectOption('network');
    await page.getByLabel('Address').fill('10.0.0.9');
    await page.getByLabel('PIN').fill('4711');
    await page.getByLabel('Your password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Add Printer' }).click();
    await expect(page).toHaveURL('/admin/printers');
    await page.goto('/admin/printers?paged=99');
    await page.getByRole('link', { name: `Edit ${name}` }).click();
    const pin = page.getByRole('region', { name: 'Printer' }).getByText('4711');
    await expect(pin).toBeVisible();

    const address = page.getByLabel('Address');
    await address.fill('10.0.0.77');
    await page.getByLabel('Your password').fill(PASSWORD);
    await context.clearCookies();
    await page.getByRole('button', { name: 'Update Printer' }).click();
    await expect(said(page)).toContainText(SIGNED_OUT);
    await expect(pin).toHaveCount(0);
    // The other tab says that it shows the sign-in page, which empties every page that shows more.
    await signsInFromTheLink(page);
    await expect(address).toHaveValue('10.0.0.77');
    await page.getByLabel('Your password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Update Printer' }).click();
    await expect(page.locator('.notice-success')).toHaveText('Printer updated.');
    await expect(address).toHaveValue('10.0.0.77');
    await expect(pin).toBeVisible();
});
