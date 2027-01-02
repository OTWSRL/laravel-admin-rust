import { expect, test, type Page, type Route } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { editorStands } from './still';

/**
 * A form that somebody typed into asks before it is left, on every way out of it: a link, a step back, and what only the
 * browser knows of, a reload or a closed tab. It asks for words that would be lost and for nothing else. Each engine has its
 * own order for a step back and for its own question (see playwright.config.ts for running Firefox and WebKit).
 *
 * A task's form is drawn inside the open page. A door sign's has an editor, whose pictures come from elsewhere, so the browser
 * loads it as a page of its own: a step back from there is the browser's, and so is the question.
 */

const LOST = 'The changes you made will be lost if you navigate away from this page.';

/** Names no other engine's run left behind: the records are kept while the server runs. */
const run = Date.now().toString(36);

async function signIn(page: Page, site = '') {
    await page.goto(`${site}/admin`);
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(heading(page, 'Dashboard')).toBeVisible();
}

/** What the page was asked for, or by whom, and what it is told: to stay, until a test says otherwise. */
function questions(page: Page) {
    const heard = { asked: [] as string[], leaves: false };
    page.on('dialog', (dialog) => {
        heard.asked.push(dialog.type() === 'beforeunload' ? 'the browser' : dialog.message());
        void (heard.leaves ? dialog.accept() : dialog.dismiss());
    });

    return heard;
}

const menu = (page: Page, name: string) => page.getByRole('navigation', { name: 'Main menu' }).getByRole('link', { name, exact: true }).first();
const heading = (page: Page, name: string) => page.getByRole('heading', { name, level: 1 });
const minutes = (page: Page) => page.getByLabel('How many minutes it takes');
const words = (page: Page) => page.getByLabel('Words');
const step = (page: Page, by: number) => page.evaluate((by) => history.go(by), by);
const reload = (page: Page) => page.evaluate(() => void setTimeout(() => location.reload()));

/** Adds a record without any form, and answers its name. */
async function add(page: Page, list: 'tasks' | 'signs', name: string, values: Record<string, string>) {
    const called = `${name} ${run}`;
    const answer = await page.evaluate(
        async ([path, values]) => {
            const token = decodeURIComponent(/XSRF-TOKEN=([^;]+)/.exec(document.cookie)?.[1] ?? '');
            const headers = { 'Content-Type': 'application/json', 'X-XSRF-TOKEN': token };

            return (await fetch(path, { method: 'POST', redirect: 'manual', headers, body: JSON.stringify({ values }) })).type;
        },
        [`/admin/${list}`, { [list === 'signs' ? 'room' : 'title']: called, ...values }] as const,
    );
    expect(answer).toBe('opaqueredirect');

    return called;
}

const addTask = (page: Page, name: string) => add(page, 'tasks', name, { kind: 'call', owner: '1', minutes: '5' });

/** Comes to the form of a task by links alone, so that all of it is one document. */
async function openTask(page: Page, name: string, holds = '5') {
    await menu(page, 'Tasks').click();
    await page.getByRole('link', { name: `Edit ${name}`, exact: true }).click();
    await expect(minutes(page)).toHaveValue(holds);
}

async function openSign(page: Page, name: string, holds = 'Knock first.') {
    await menu(page, 'Signs').click();
    await page.getByRole('link', { name: `Edit ${name}`, exact: true }).click();
    await expect(words(page)).toHaveValue(holds);
    await editorStands(page);
}

test('a link asks before it leaves a form with words in it, and whoever stays has them', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    const name = await addTask(page, 'Left');
    await openTask(page, name);
    const form = page.url();
    await minutes(page).fill('15');
    for (const link of [menu(page, 'Signs'), page.getByRole('link', { name: 'All Tasks' })]) {
        heard.asked.length = 0;
        await link.click();
        await expect.poll(() => heard.asked).toEqual([LOST]);
    }
    for (const way of [page.getByRole('link', { name: 'Edit Profile' }), page.getByRole('button', { name: 'Log Out' })]) {
        const account = page.getByRole('button', { name: /Howdy/ });
        if ((await account.getAttribute('aria-expanded')) !== 'true') await account.click();
        heard.asked.length = 0;
        await way.click();
        await expect.poll(() => heard.asked).toEqual([LOST]);
    }
    await expect(page).toHaveURL(form);
    await expect(minutes(page)).toHaveValue('15');

    heard.leaves = true;
    heard.asked.length = 0;
    await page.getByRole('link', { name: 'All Tasks' }).click();
    await expect(heading(page, 'Tasks')).toBeVisible();
    // There is nothing to lose there. It is asked once also where the page that follows is loaded by the browser.
    const sign = await add(page, 'signs', 'Left', { words: 'Knock first.' });
    await openSign(page, sign);
    expect(heard.asked).toEqual([LOST]);
    await words(page).fill('Knock twice.');
    await menu(page, 'Signs').click();
    await page.getByRole('link', { name: `Edit ${sign}`, exact: true }).click();
    await expect(words(page)).toHaveValue('Knock first.');
    await words(page).fill('Knock twice.');
    await menu(page, 'Notes').click();
    await expect(heading(page, 'Notes')).toBeVisible();
    expect(heard.asked).toEqual([LOST, LOST, LOST]);
});

test('a step back or forward asks too, and whoever stays is where they were', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    const name = await addTask(page, 'Stepped');
    await openTask(page, name);
    const form = page.url();
    await minutes(page).fill('15');
    // The list, twice, and what lies behind the list.
    for (const by of [-1, -1, -2]) {
        heard.asked.length = 0;
        await step(page, by);
        await expect.poll(() => heard.asked).toEqual([LOST]);
        await expect(page).toHaveURL(form);
        await expect(minutes(page)).toHaveValue('15');
    }

    // Whoever goes is asked once, and is where a step back leads.
    heard.leaves = true;
    heard.asked.length = 0;
    await step(page, -1);
    await expect(heading(page, 'Dashboard')).toBeVisible();
    await expect(page).toHaveURL('/admin');
    expect(heard.asked).toEqual([LOST]);

    // Forward again the form is as it is stored, and there is nothing to ask.
    await step(page, 1);
    await expect(minutes(page)).toHaveValue('5');
    await menu(page, 'Tasks').click();
    await expect(heading(page, 'Tasks')).toBeVisible();
    await step(page, -1);
    await expect(minutes(page)).toHaveValue('5');
    await minutes(page).fill('45');
    heard.leaves = false;
    await step(page, 1);
    await expect.poll(() => heard.asked).toEqual([LOST, LOST]);
    await expect(page).toHaveURL(form);
    await expect(minutes(page)).toHaveValue('45');

    // It is the same form as before: it is saved as ever.
    await page.getByRole('button', { name: 'Update Task' }).click();
    await expect(page.getByRole('status')).toHaveText('Task updated.');
    await expect(minutes(page)).toHaveValue('45');
    // After the step forward it lies in front of the page that it was left for.
    await step(page, -1);
    await expect(heading(page, 'Tasks')).toBeVisible();
    expect(heard.asked).toEqual([LOST, LOST]);
});

test('a reload, another address, a step to another document and a closed tab are asked about in the browser’s own words', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    const name = await add(page, 'signs', 'Reloaded', { words: 'Knock first.' });
    await openSign(page, name);
    const form = page.url();
    await words(page).click();
    await page.keyboard.type('Wait. ');
    const ways = [
        () => reload(page),
        () => page.evaluate(() => void setTimeout(() => location.assign('/admin/shelves'))),
        () => page.locator('#wp-admin-bar-site-name a').click({ noWaitAfter: true }),
        () => step(page, -1),
        () => page.close({ runBeforeUnload: true }),
    ];
    for (const way of ways) {
        heard.asked.length = 0;
        await way();
        await expect.poll(() => heard.asked).toEqual(['the browser']);
        expect(page.isClosed()).toBe(false);
        await expect(page).toHaveURL(form);
        await expect(words(page)).toHaveValue(/Wait/);
    }
    // Taken back, there is nothing to ask about.
    await words(page).fill('Knock first.');
    heard.asked.length = 0;
    await page.reload();
    await editorStands(page);
    expect(heard.asked).toEqual([]);
    // The words in a package's box are the form's.
    await page.getByRole('group', { name: 'Lock and key' }).getByLabel('Opens with').selectOption('A card');
    await reload(page);
    await expect.poll(() => heard.asked).toEqual(['the browser']);
});

test('a form is left without a word where nobody typed anything', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    const leave = async () => {
        await menu(page, 'Shelves').click();
        await expect(heading(page, 'Shelves')).toBeVisible();
    };
    // Written by something else: the editor has other ways with it, which are nobody's words.
    const notes = '<P>One<br>two &nbsp;three</P>\n\n<div><b>four</b></div><p></p>';
    const name = await add(page, 'signs', 'Untouched', { words: 'Knock first.', notes });
    await openSign(page, name);
    await leave();

    await openSign(page, name);
    const written = page.locator('iframe').contentFrame().getByText('four');
    await written.click();
    await page.getByRole('tab', { name: 'Text' }).click();
    await page.getByRole('tab', { name: 'Visual' }).click();
    await written.click();
    await words(page).click();
    await leave();

    // Typed and taken back again.
    await openSign(page, name);
    await words(page).fill('Boots.');
    await words(page).fill('Knock first.');
    await leave();

    // The own password, which a save takes, is nothing that is kept.
    await page.goto('/admin/printers/new');
    await page.getByLabel('Your password').fill('typed for nothing');
    await leave();
    expect(heard.asked).toEqual([]);
});

test('a save is no way out, and one that came to nothing leaves words that are asked about', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    const name = await addTask(page, 'Saved');
    await openTask(page, name);
    const update = page.getByRole('button', { name: 'Update Task' });
    const saves = (answered: (route: Route) => Promise<void>) =>
        page.route('**/admin/tasks/*/edit', (route) => (route.request().method() === 'PUT' ? answered(route) : route.continue()));

    // Refused, lost on its way, or over a limit: the words are here and nowhere else.
    await page.getByLabel('Title').fill('');
    await minutes(page).fill('15');
    for (const [says, answered] of [
        ['Title is required.', (route: Route) => route.continue()],
        ['The connection was lost', (route: Route) => route.abort()],
        [
            'That took too long',
            (route: Route) => route.fulfill({ status: 504, json: { message: 'That took too long, so nothing was changed.', nothing_changed: true } }),
        ],
    ] as const) {
        await saves(answered);
        await update.click();
        await expect(page.getByText(says)).toBeVisible();
        for (const [way, asks] of [
            [() => menu(page, 'Signs').click(), LOST],
            [() => reload(page), 'the browser'],
        ] as const) {
            heard.asked.length = 0;
            await way();
            await expect.poll(() => heard.asked).toEqual([asks]);
        }
        await expect(minutes(page)).toHaveValue('15');
        await page.unroute('**/admin/tasks/*/edit');
    }

    heard.asked.length = 0;
    await page.getByLabel('Title').fill(name);
    await update.click();
    await expect(page.getByRole('status')).toHaveText('Task updated.');
    await menu(page, 'Signs').click();
    await expect(heading(page, 'Signs')).toBeVisible();

    // A save whose answer is a page that the browser loads by itself, as one that shows pictures from elsewhere.
    await openTask(page, name, '15');
    await minutes(page).fill('30');
    let saved = 0;
    await saves(async (route) => {
        saved = (await route.fetch({ maxRedirects: 0 })).status();
        await route.fulfill({ status: 409, headers: { 'X-Inertia-Location': '/admin/tasks' } });
    });
    await update.click();
    await expect(heading(page, 'Tasks')).toBeVisible();
    expect(saved).toBe(303);
    await openTask(page, name, '30');
    expect(heard.asked).toEqual([]);
});

test('a form that is on its way to be saved is not left without a question', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    const name = await addTask(page, 'Slow');
    await openTask(page, name);
    const form = page.url();
    await minutes(page).fill('15');
    let answer = () => {};
    const answered = new Promise<void>((goOn) => (answer = goOn));
    await page.route('**/admin/tasks/*/edit', async (route) => {
        if (route.request().method() === 'PUT') await answered;
        await route.continue();
    });
    await page.getByRole('button', { name: 'Update Task' }).click();
    for (const way of [() => menu(page, 'Notes').click(), () => step(page, -1)]) {
        heard.asked.length = 0;
        await way();
        await expect.poll(() => heard.asked).toEqual([LOST]);
        await expect(page).toHaveURL(form);
    }
    answer();
    await expect(page.getByRole('status')).toHaveText('Task updated.');
    await expect(minutes(page)).toHaveValue('15');
    heard.asked.length = 0;
    await menu(page, 'Notes').click();
    await expect(heading(page, 'Notes')).toBeVisible();
    expect(heard.asked).toEqual([]);
});

test('a yes is for one way out, and is asked for again where that led nowhere', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    const name = await addTask(page, 'Kept');
    await openTask(page, name);
    const form = page.url();
    await minutes(page).fill('15');
    // The browser is told to load a page, and gets none.
    let loads = 0;
    await page.route('**/admin/notes', async (route) => {
        const visit = route.request().headers()['x-inertia'] !== undefined;
        if (!visit) loads += 1;
        await route.fulfill(visit ? { status: 409, headers: { 'X-Inertia-Location': '/admin/notes' } } : { status: 204 });
    });
    heard.leaves = true;
    // Playwright's click would wait for that load to end, and on a busy machine misses that it has.
    await menu(page, 'Notes').click({ noWaitAfter: true });
    await expect.poll(() => loads).toBe(1);
    expect(heard.asked).toEqual([LOST]);
    heard.leaves = false;
    await reload(page);
    await expect.poll(() => heard.asked).toEqual([LOST, 'the browser']);
    await menu(page, 'Tasks').click();
    await expect.poll(() => heard.asked).toEqual([LOST, 'the browser', LOST]);
    await expect(page).toHaveURL(form);
    await expect(minutes(page)).toHaveValue('15');
});

test('a yes ends with the visit it was for, where that came to nothing', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    const name = await addTask(page, 'Unanswered');
    await openTask(page, name);
    const form = page.url();
    await minutes(page).fill('15');
    for (const [says, answered] of [
        ['The connection was lost. Try again.', (route: Route) => route.abort()],
        ["The site can't answer just now. Try again.", (route: Route) => route.fulfill({ status: 504, body: 'Gateway Timeout' })],
    ] as const) {
        await page.route('**/admin/notes', answered);
        heard.leaves = true;
        heard.asked.length = 0;
        await menu(page, 'Notes').click();
        await expect(page.getByText(says)).toBeVisible();
        expect(heard.asked).toEqual([LOST]);
        heard.leaves = false;
        await menu(page, 'Signs').click();
        await expect.poll(() => heard.asked).toEqual([LOST, LOST]);
        await reload(page);
        await expect.poll(() => heard.asked).toEqual([LOST, LOST, 'the browser']);
        await expect(page).toHaveURL(form);
        await expect(minutes(page)).toHaveValue('15');
        await page.unroute('**/admin/notes');
    }
});

test('what is done to the record itself asks for nothing but what it asks anyway', async ({ page }) => {
    const heard = questions(page);
    heard.leaves = true;
    await signIn(page);
    await page.goto('/admin/shelves');
    const name = `Gone ${run}`;
    await page.getByLabel('Name (required)').fill(name);
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(page.getByRole('status')).toHaveText('Shelf added.');
    await page.getByRole('link', { name: `Edit ${name}`, exact: true }).click();
    await expect(heading(page, 'Edit Shelf')).toBeVisible();
    await page.getByLabel('Name (required)').fill('Something else');
    await page.getByRole('button', { name: 'Delete', exact: true }).click();
    await expect(heading(page, 'Shelves')).toBeVisible();
    await expect(page.getByRole('row').filter({ hasText: name })).toHaveCount(0);
    expect(heard.asked).toEqual([]);
});

test('words are asked about once they are kept as a draft, too', async ({ page }) => {
    const heard = questions(page);
    await page.clock.install();
    await signIn(page);
    await page.goto('/admin/signs/new');
    await editorStands(page);
    const room = page.getByRole('textbox', { name: 'Room' });
    await room.fill(`Cellar ${run}`);
    await page.clock.runFor(100);
    await page.clock.runFor(61_000);
    await expect(page.locator('.autosave-message')).toHaveText(/^Draft saved at/);
    await expect(page).toHaveURL(/\/admin\/signs\/\w+\/edit$/);
    for (const [way, asks] of [
        [() => menu(page, 'Shelves').click(), LOST],
        [() => reload(page), 'the browser'],
    ] as const) {
        heard.asked.length = 0;
        await way();
        await expect.poll(() => heard.asked).toEqual([asks]);
    }
    await expect(room).toHaveValue(`Cellar ${run}`);
});

test('the form beside a list is asked about where the list would empty it, and not where it stays', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    await page.goto('/admin/shelves');
    const name = page.getByLabel('Name (required)');
    await name.fill(`Lower ${run}`);
    await page.getByRole('button', { name: 'Add Shelf' }).click();
    await expect(page.getByRole('status')).toHaveText('Shelf added.');
    await expect(name).toHaveValue('');
    await menu(page, 'Notes').click();
    await expect(heading(page, 'Notes')).toBeVisible();
    expect(heard.asked).toEqual([]);
    await page.goto('/admin/shelves');

    await name.fill('Half a shelf');
    await page.getByLabel('Search Shelves').fill('Lower');
    await page.getByRole('button', { name: 'Search Shelves' }).click();
    await expect.poll(() => heard.asked).toEqual([LOST]);
    await expect(page).toHaveURL('/admin/shelves');
    await expect(name).toHaveValue('Half a shelf');

    // An action of the list leaves the form as it is.
    heard.asked.length = 0;
    const row = page.getByRole('row').filter({ hasText: `Lower ${run}` });
    await row.hover();
    await row.getByRole('button', { name: 'Delete' }).click();
    await expect(row).toHaveCount(0);
    await expect(name).toHaveValue('Half a shelf');
    expect(heard.asked).toEqual([]);
});

/** Adds a printer whose form shows its PIN to whoever typed their password lately, and opens it. */
async function openPrinter(page: Page, name: string) {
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
    await expect(page.getByRole('region', { name: 'Printer' }).getByText('4711')).toBeVisible();
    await page.getByLabel('Address').fill('10.0.0.77');
}

test('a page that shows more to whoever typed their password asks without stopping its clock', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    await openPrinter(page, `Hall ${run}`);
    const form = page.url();
    const own = page.getByRole('dialog', { name: LOST });
    for (const way of [() => menu(page, 'Shelves').click(), () => step(page, -1)]) {
        await way();
        await expect(own).toBeVisible();
        await own.getByRole('button', { name: 'Cancel' }).click();
        await expect(own).toHaveCount(0);
        await expect(page).toHaveURL(form);
        await expect(page.getByLabel('Address')).toHaveValue('10.0.0.77');
    }
    await step(page, -1);
    await own.getByRole('button', { name: 'OK' }).click();
    await expect(heading(page, 'Printers')).toBeVisible();
    expect(heard.asked).toEqual([]);
});

test('nothing holds back a page that is taken away', async ({ page, context }) => {
    const heard = questions(page);
    await signIn(page);
    await openPrinter(page, `Porch ${run}`);
    const other = await context.newPage();
    await other.goto('/admin');
    await other.getByRole('button', { name: /Howdy/ }).click();
    await other.getByRole('button', { name: 'Log Out' }).click();
    await expect(other).toHaveURL('/admin/login');
    await expect(page).toHaveURL('/admin/login');
    expect(heard.asked).toEqual([]);
});

test('a step back asks where the browser can’t keep its history secret, too', async ({ page, baseURL, browserName }) => {
    test.skip(browserName !== 'chromium', 'only Chromium is told where this name leads');
    const heard = questions(page);
    await signIn(page, `http://admin.example.test:${new URL(baseURL ?? '').port}`);
    expect(await page.evaluate(() => window.isSecureContext)).toBe(false);
    const name = await addTask(page, 'Named');
    await openTask(page, name);
    const form = page.url();
    await minutes(page).fill('15');
    await step(page, -1);
    await expect.poll(() => heard.asked).toEqual([LOST]);
    await expect(page).toHaveURL(form);
    await expect(minutes(page)).toHaveValue('15');
    heard.leaves = true;
    await step(page, -1);
    await expect(heading(page, 'Tasks')).toBeVisible();
    expect(heard.asked).toEqual([LOST, LOST]);
});

/**
 * A package's own page says by its script that it holds something. The example's floor plan says so of a name that has no desk
 * yet. What no script of the example does is done by others, which the tests put beside it.
 */

const who = (page: Page) => page.getByLabel('Name', { exact: true });
const give = (page: Page) => page.getByRole('button', { name: 'Give them this desk' });

async function openPlan(page: Page) {
    await menu(page, 'Floor plan').click();
    await expect(heading(page, 'Floor 1')).toBeVisible();
    await expect(page.locator('body')).toHaveClass(/has-floor-plan/);
}

/** How many times the page has asked the browser to hear of it before it is left. */
async function countsListeners(page: Page) {
    await page.addInitScript(() => {
        const standing = new Set<unknown>();
        const { addEventListener: adds, removeEventListener: removes } = window;
        const counts = (type: string, change: () => void) => type === 'beforeunload' && change();
        window.addEventListener = function (this: Window, ...[type, listener, ...more]: Parameters<typeof adds>) {
            counts(type, () => standing.add(listener));
            return adds.call(this, type, listener, ...more);
        } as typeof adds;
        window.removeEventListener = function (this: Window, ...[type, listener, ...more]: Parameters<typeof removes>) {
            counts(type, () => standing.delete(listener));
            return removes.call(this, type, listener, ...more);
        } as typeof removes;
        Object.assign(window, { standing });
    });

    return () => page.evaluate(() => (window as unknown as { standing: Set<unknown> }).standing.size);
}

type Given = { unsaved(has: boolean): void };
type Handed = { given: Given[] };

/** Puts so many scripts beside the plan's own, each of which hands out what the admin gave it. */
async function withOthers(page: Page, many: number) {
    await page.route('**/vendor/floor/other-*.js', (route) =>
        route.fulfill({ contentType: 'text/javascript', body: 'export default (page, given) => void (window.given ??= []).push(given);' }),
    );
    await page.route(/\/admin\/floor-plan/, async (route) => {
        if (route.request().headers()['x-inertia'] === undefined || route.request().method() !== 'GET') return route.continue();
        const response = await route.fetch();
        const json = await response.json();
        for (let one = 0; one < many; one += 1) json.props.options.scripts.push(`/vendor/floor/other-${one}.js`);
        await route.fulfill({ response, json });
    });
}

/** What the script `at` of them says of itself. They are counted on from page to page. */
async function says(page: Page, at: number, has: boolean) {
    await page.waitForFunction((at) => (window as unknown as Partial<Handed>).given?.[at] !== undefined, at);
    await page.evaluate(([at, has]) => (window as unknown as Handed).given[at]?.unsaved(has), [at, has] as const);
}

test('what the script of a package’s page holds is asked about on each way out of it', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    await menu(page, 'Cupboard').click();
    await expect(heading(page, 'What is left in the cupboard')).toBeVisible();
    await openPlan(page);
    await menu(page, 'Notes').click();
    await expect(heading(page, 'Notes')).toBeVisible();
    await step(page, -1);
    await expect(heading(page, 'Floor 1')).toBeVisible();
    expect(heard.asked).toEqual([]);

    await who(page).fill('Half a na');
    const account = page.getByRole('button', { name: /Howdy/ });
    for (const way of [
        () => menu(page, 'Tasks').click(),
        () => page.getByRole('link', { name: 'Floor 2' }).click(),
        // Forward first: whoever stays has nothing in front of them any more.
        () => step(page, 1),
        () => step(page, -1),
        // The page lies behind itself by now, which is the one way that loses nothing. What lies behind that is another.
        () => step(page, -3),
        async () => {
            await account.click();
            await page.getByRole('button', { name: 'Log Out' }).click();
        },
    ]) {
        heard.asked.length = 0;
        await way();
        await expect.poll(() => heard.asked).toEqual([LOST]);
        await expect(page).toHaveURL('/admin/floor-plan');
        await expect(who(page)).toHaveValue('Half a na');
        await expect(page.locator('body')).toHaveClass(/has-floor-plan/);
    }

    // Whoever goes is asked once, and the page after it has nothing to lose.
    heard.leaves = true;
    heard.asked.length = 0;
    await page.getByRole('link', { name: 'Floor 2' }).click();
    await expect(heading(page, 'Floor 2')).toBeVisible();
    await expect(who(page)).toHaveValue('');
    await menu(page, 'Notes').click();
    await expect(heading(page, 'Notes')).toBeVisible();
    expect(heard.asked).toEqual([LOST]);
    await step(page, -1);
    await expect(heading(page, 'Floor 2')).toBeVisible();
    await who(page).fill('Half a na');
    await step(page, 1);
    await expect(heading(page, 'Notes')).toBeVisible();
    expect(heard.asked).toEqual([LOST, LOST]);
});

test('a reload and a closed tab are asked about while such a page holds something, and only then', async ({ page }) => {
    const heard = questions(page);
    const standing = await countsListeners(page);
    await signIn(page);
    const atRest = await standing();
    await openPlan(page);
    expect(await standing()).toBe(atRest);
    await who(page).fill('Half a na');
    expect(await standing()).toBe(atRest + 1);
    for (const way of [
        () => reload(page),
        () => page.evaluate(() => void setTimeout(() => location.assign('/admin/shelves'))),
        () => page.close({ runBeforeUnload: true }),
    ]) {
        heard.asked.length = 0;
        await way();
        await expect.poll(() => heard.asked).toEqual(['the browser']);
        expect(page.isClosed()).toBe(false);
        await expect(who(page)).toHaveValue('Half a na');
    }

    // Taken back, there is nothing to ask about, and nobody who listens: a page that does may not be kept for a step back.
    await who(page).fill('');
    expect(await standing()).toBe(atRest);
    heard.asked.length = 0;
    await page.reload();
    await who(page).fill('Half a na');
    heard.leaves = true;
    await menu(page, 'Notes').click();
    await expect(heading(page, 'Notes')).toBeVisible();
    expect(await standing()).toBe(atRest);
    expect(heard.asked).toEqual([LOST]);
});

test('such a page is held by each of its scripts, and by none that was left', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    await withOthers(page, 2);
    await openPlan(page);
    const isAsked = async () => {
        heard.asked.length = 0;
        await menu(page, 'Notes').click();
        await expect.poll(() => heard.asked).toEqual([LOST]);
        await expect(heading(page, 'Floor 1')).toBeVisible();
    };
    await says(page, 0, true);
    await says(page, 1, true);
    await isAsked();
    await says(page, 0, false);
    await isAsked();
    // Said twice is said once.
    await says(page, 1, true);
    await says(page, 1, false);
    heard.asked.length = 0;
    await menu(page, 'Notes').click();
    await expect(heading(page, 'Notes')).toBeVisible();
    expect(heard.asked).toEqual([]);

    // One that forgets to take it back holds its own page and no other: none of the admin's, and no such page in its place.
    await openPlan(page);
    await says(page, 2, true);
    heard.leaves = true;
    await page.getByRole('link', { name: 'Floor 2' }).click();
    await expect(heading(page, 'Floor 2')).toBeVisible();
    await says(page, 4, false);
    expect(heard.asked).toEqual([LOST]);
    heard.leaves = false;
    // Nor does one that says it once its page was left.
    await says(page, 2, false);
    await says(page, 2, true);
    await menu(page, 'Notes').click();
    await expect(heading(page, 'Notes')).toBeVisible();
    await says(page, 4, true);
    await menu(page, 'Shelves').click();
    await expect(heading(page, 'Shelves')).toBeVisible();
    await page.reload();
    await expect(heading(page, 'Shelves')).toBeVisible();
    expect(heard.asked).toEqual([LOST]);
});

test('the form of such a page is sent without a question, and asked about again where that led nowhere', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    await openPlan(page);
    await who(page).fill('Nia');
    await page.getByLabel('Desk', { exact: true }).fill('5');
    await give(page).click();
    await expect(page.locator('.notice')).toContainText('Nia has desk 5.');
    expect(heard.asked).toEqual([]);

    // From here on no page comes of it, and this one goes on standing.
    let posts = 0;
    await page.route('**/admin/floor-plan/1', async (route) => {
        posts += 1;
        await route.fulfill({ status: 204 });
    });
    const isAsked = async () => {
        for (const [way, asks] of [
            [() => reload(page), 'the browser'],
            [() => menu(page, 'Notes').click(), LOST],
        ] as const) {
            heard.asked.length = 0;
            await way();
            await expect.poll(() => heard.asked).toEqual([asks]);
            await expect(who(page)).toHaveValue('Half a na');
        }
    };
    await who(page).fill('Half a na');
    await give(page).click({ noWaitAfter: true });
    await expect.poll(() => posts).toBe(1);
    expect(heard.asked).toEqual([]);
    await isAsked();

    // One that was sent while the page held nothing says nothing of what is typed after it. The browser leaves for a form at
    // once, so a second later it leaves for something else.
    await who(page).fill('');
    await who(page).press('Enter', { noWaitAfter: true });
    await expect.poll(() => posts).toBe(2);
    // Typed by the keys alone: `fill` would wait for the page that this form doesn't bring.
    await page.keyboard.type('Half a na');
    await page.waitForTimeout(1_100);
    await isAsked();
});

test('a form that leads nowhere by itself is no way out of such a page', async ({ page }) => {
    const heard = questions(page);
    await signIn(page);
    await openPlan(page);
    await who(page).fill('Half a na');
    /** Sends a form that is made like `html`, and loads the page again at once. */
    const sends = (html: string, prevents = false) =>
        page.evaluate(
            ([html, prevents]) => {
                const place = document.createElement('div');
                document.querySelector('.floor-links')?.after(place);
                place.innerHTML = html;
                if (prevents) window.addEventListener('submit', (event) => event.preventDefault(), { once: true });
                place.querySelector('button')?.click();
                setTimeout(() => location.reload());
            },
            [html, prevents] as const,
        );
    for (const [html, prevents] of [
        ['<form method="post" action="/admin/floor-plan"><button>Send</button></form>', true],
        ['<dialog open><form method="dialog"><button>Close</button></form></dialog>', false],
        ['<dialog open><form method="post"><button formmethod="dialog">Close</button></form></dialog>', false],
        ['<form action="about:blank" target="elsewhere"><button>Open</button></form>', false],
        ['<form action="about:blank"><button formtarget="elsewhere">Open</button></form>', false],
    ] as const) {
        heard.asked.length = 0;
        await sends(html, prevents);
        await expect.poll(() => heard.asked, html).toEqual(['the browser']);
        await expect(who(page)).toHaveValue('Half a na');
    }
});
