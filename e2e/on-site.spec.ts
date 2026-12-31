import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { editorStands } from './still';

/** Where a record is seen on the site, and its preview in a tab of its own, on the door signs: a record that is no post. */

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** A room no other engine's run left behind: the signs are kept while the server runs. */
const run = Date.now().toString(36);
const room = (name: string) => `${name} ${run}`;
const row = (page: Page, name: string) => page.getByRole('row').filter({ hasText: room(name) });

/** Adds a sign and stands on the list, which is told of it. */
async function sign(page: Page, name: string, hangs: boolean) {
    await signIn(page);
    await page.goto('/admin/signs/new');
    await page.getByRole('textbox', { name: 'Room' }).fill(room(name));
    await page.getByLabel('Words').fill('Knock first.');
    await editorStands(page);
    await page.getByRole('checkbox', { name: 'Hangs' }).setChecked(hangs);
    await page.getByRole('button', { name: 'Add Sign' }).click();
    await expect(page.getByRole('status')).toContainText('Sign added.');
}

async function edit(page: Page, name: string) {
    await page.getByRole('link', { name: `Edit ${room(name)}`, exact: true }).click();
    await expect(page.getByRole('textbox', { name: 'Room' })).toHaveValue(room(name));
    await editorStands(page);
}

const button = (page: Page) => page.getByRole('button', { name: /^Preview/ });
const told = (page: Page) => page.locator('.preview-message');

/**
 * Presses the button, and hands over the one tab beside the form once the site's page is in it. The tab from before
 * may be the one, or be closed for it: which of the two is the engine's.
 */
async function preview(page: Page, forms = 1): Promise<Page> {
    await button(page).click();
    await expect(button(page)).toBeEnabled();
    const tabs = () =>
        page
            .context()
            .pages()
            .filter((tab) => !tab.isClosed() && /\/preview(\/|$)/.test(tab.url()));
    await expect.poll(() => tabs().length).toBe(forms);
    const tab = tabs().at(-1)!;
    await tab.waitForLoadState();

    return tab;
}

test('a sign that hangs is linked to from its row, its form and the message after a save', async ({ page }) => {
    await sign(page, 'Lobby', true);
    const view = row(page, 'Lobby').getByRole('link', { name: `View “${room('Lobby')}”` });
    const address = await view.getAttribute('href');
    expect(address).toMatch(new RegExp(`^/signs/lobby-${run}-\\d+$`));
    await expect(page.getByRole('status').getByRole('link', { name: 'View sign' })).toHaveAttribute('href', address!);
    await expect(row(page, 'Lobby').getByRole('link', { name: /Preview/ })).toHaveCount(0);

    await edit(page, 'Lobby');
    const permalink = page.getByRole('link', { name: `http://127.0.0.1:8765${address}` });
    await expect(permalink).toHaveAttribute('href', address!);
    await page.getByLabel('Words').fill('Come in.');
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await page.getByRole('status').getByRole('link', { name: 'View sign' }).click();
    await expect(page).toHaveURL(address!);
    await expect(page.getByText('Come in.')).toBeVisible();

    // Taken off the door, it is found nowhere, and nothing says where it was.
    await page.goto('/admin/signs');
    await edit(page, 'Lobby');
    await page.getByRole('checkbox', { name: 'Hangs' }).uncheck();
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(page.getByRole('status')).toHaveText('Sign updated.');
    await expect(permalink).toHaveCount(0);
    await expect(button(page)).toHaveText('Preview (opens in a new tab)');
    expect((await page.request.get(address!)).status()).toBe(404);
});

test('a sign in a room of another one is linked to by its whole path', async ({ page }) => {
    await sign(page, 'Attic / Loft', true);
    const view = row(page, 'Attic / Loft').getByRole('link', { name: `View “${room('Attic / Loft')}”` });
    const address = await view.getAttribute('href');
    expect(address).toMatch(new RegExp(`^/signs/attic/loft-${run}-\\d+$`));
    await expect(page.getByRole('status').getByRole('link', { name: 'View sign' })).toHaveAttribute('href', address!);

    await edit(page, 'Attic / Loft');
    await page.getByRole('link', { name: `http://127.0.0.1:8765${address}` }).click();
    await expect(page).toHaveURL(address!);
    await expect(page.getByRole('heading', { name: room('Attic / Loft'), level: 1 })).toBeVisible();
});

test('a sign that hangs nowhere is previewed from its row, on the site’s own page', async ({ page }) => {
    await sign(page, 'Cellar', false);
    await expect(page.getByRole('status')).toHaveText('Sign added.');
    const cellar = row(page, 'Cellar');
    await expect(cellar.getByRole('link', { name: /View/ })).toHaveCount(0);
    await cellar.hover();
    await cellar.getByRole('link', { name: `Preview “${room('Cellar')}”` }).click();
    await expect(page).toHaveURL(/\/admin\/signs\/\d+\/preview$/);
    await expect(page.getByRole('heading', { name: room('Cellar'), level: 1 })).toBeVisible();
    await expect(page.locator('#wpwrap')).toHaveCount(0);
});

test('a preview has what is typed, in one tab of its own, and changes nothing', async ({ page }) => {
    await sign(page, 'Kitchen', true);
    const address = await row(page, 'Kitchen').getByRole('link', { name: /View/ }).getAttribute('href');
    await edit(page, 'Kitchen');
    await expect(button(page)).toHaveText('Preview Changes (opens in a new tab)');

    // Nothing is typed: nothing is sent, and the page is the one a visitor sees.
    const sent: string[] = [];
    page.on('request', (request) => request.method() !== 'GET' && sent.push(new URL(request.url()).pathname));
    let tab = await preview(page);
    await expect(tab).toHaveURL(/\/preview$/);
    await expect(tab.getByText('Knock first.')).toBeVisible();
    expect(sent).toEqual([]);
    expect(await tab.evaluate(() => window.opener)).toBeNull();

    await page.getByLabel('Words').fill('Mind the step.');
    tab = await preview(page);
    await expect(tab).toHaveURL(/\/preview\/\d+$/);
    await expect(tab.getByText('Mind the step.')).toBeVisible();
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatch(/\/autosave$/);
    await expect(page.locator('.autosave-message')).toHaveText(/^Draft saved at/);

    // A visitor sees what they saw, whatever stands behind the page's own address.
    for (const query of ['', '?preview=1&autosave=1', '?preview=true']) {
        const visitor = await page.request.get(address! + query);
        expect(await visitor.text()).toContain('Knock first.');
    }

    // Kept already: the next preview sends nothing, and the save that follows is made.
    tab = await preview(page);
    expect(sent).toHaveLength(1);
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(page.getByRole('status')).toContainText('Sign updated.');
    await expect(page.getByText('There is an autosave')).toHaveCount(0);
    // The tab that is still open shows the sign as it is now, and not what was kept for it once.
    await tab.reload();
    await expect(tab.getByText('Mind the step.')).toBeVisible();
    await page.getByLabel('Words').fill('Mind the cat.');
    const saved = page.waitForResponse((response) => response.request().method() === 'PUT');
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await saved;
    await tab.reload();
    await expect(tab.getByText('Mind the cat.')).toBeVisible();
});

test('a new form becomes a draft to be previewed, and an empty one is previewed nowhere', async ({ page, context }) => {
    await signIn(page);
    await page.goto('/admin/signs/new');
    await editorStands(page);
    await button(page).click();
    await expect(told(page)).toHaveText('There is nothing to preview yet. Write something first.');
    expect(context.pages()).toHaveLength(1);

    await page.getByRole('textbox', { name: 'Room' }).fill(room('Attic'));
    await page.getByRole('checkbox', { name: 'Hangs' }).check();
    const tab = await preview(page);
    await expect(tab.getByRole('heading', { name: room('Attic') })).toBeVisible();
    await expect(page).toHaveURL(/\/admin\/signs\/\d+\/edit$/);
    await expect(told(page)).toHaveText('The preview shows Hangs as last saved.');
    await expect(page.getByRole('checkbox', { name: 'Hangs' })).toBeChecked();
});

test('what could not be kept is not previewed, and what was kept before is not shown for it', async ({ page, context }) => {
    await sign(page, 'Garage', false);
    await edit(page, 'Garage');
    await page.getByLabel('Words').fill('First.');
    await (await preview(page)).close();

    await page.route('**/autosave', (route) => route.fulfill({ status: 503, body: '' }));
    await page.getByLabel('Words').fill('Second.');
    await button(page).click();
    await expect(told(page)).toHaveText('There is no preview: what you typed could not be kept.');
    await expect(page.locator('.autosave-message')).toHaveText(/could not be kept just now/);
    await expect.poll(() => context.pages().length).toBe(1);

    await page.unroute('**/autosave');
    const tab = await preview(page);
    await expect(tab.getByText('Second.')).toBeVisible();
    await expect(told(page)).toHaveText('');
});

/** A minute passes on the page, whose clock is in the test's hands: the form is kept. */
async function minute(page: Page) {
    await page.clock.runFor(100);
    await page.clock.runFor(61_000);
}

test('a preview that is asked for while the form is being kept has the words of now', async ({ page }) => {
    await page.clock.install();
    await sign(page, 'Stairs', false);
    await edit(page, 'Stairs');
    let release = () => {};
    const held = new Promise<void>((go) => (release = go));
    let asked = 0;
    await page.route('**/autosave', async (route) => {
        asked += 1;
        if (asked === 1) await held;
        await route.continue();
    });
    await page.getByLabel('Words').fill('Hold the rail.');
    await minute(page);
    await expect.poll(() => asked).toBe(1);
    await page.getByLabel('Words').fill('Hold the rail tightly.');
    setTimeout(release, 500);
    const tab = await preview(page);
    await expect(tab.getByText('Hold the rail tightly.')).toBeVisible();
    expect(asked).toBe(2);
});

test('a form that is opened again is previewed as it stands, and not with the words that were kept beside it', async ({ page }) => {
    await page.clock.install();
    await sign(page, 'Landing', false);
    await edit(page, 'Landing');
    await page.getByLabel('Words').fill('Never saved.');
    await minute(page);
    await expect(page.locator('.autosave-message')).toHaveText(/^Draft saved at/);
    await page.goto(page.url());
    await editorStands(page);
    await expect(page.getByText('There is an autosave')).toBeVisible();
    await expect(page.getByLabel('Words')).toHaveValue('Knock first.');

    const tab = await preview(page);
    await expect(tab).toHaveURL(/\/preview$/);
    await expect(tab.getByText('Knock first.')).toBeVisible();
});

test('nothing below the editor moves while it starts', async ({ page }) => {
    await signIn(page);
    let waits = Promise.resolve();
    await page.route('**/vendor/admin/editor.js*', async (route) => {
        await waits;
        await route.continue();
    });
    for (const width of [1280, 390]) {
        await page.setViewportSize({ width, height: 800 });
        let come = () => {};
        waits = new Promise((done) => (come = done));
        // Firefox counts the editor's file as part of the page.
        await page.goto('/admin/signs/0/edit', { waitUntil: 'commit' });
        await button(page).scrollIntoViewIfNeeded();
        const place = async () => Math.round((await button(page).boundingBox())!.y);
        const before = await place();
        come();
        await editorStands(page);
        expect(await place(), `${width} wide`).toBe(before);
    }
    // Whoever makes the editor smaller has no gap under it.
    const rich = page.locator('.rich-text');
    const height = async () => (await rich.boundingBox())!.height;
    const whole = await height();
    await rich.locator('.tox-tinymce').evaluate((one) => (one.style.height = '300px'));
    expect(whole - (await height())).toBe(120);
});

test('a browser that opens no tab is told of, and the form is as it was', async ({ page }) => {
    await sign(page, 'Porch', false);
    await edit(page, 'Porch');
    await page.getByLabel('Words').fill('Wipe your feet.');
    await page.evaluate(() => {
        window.open = () => null;
    });
    await button(page).click();
    await expect(told(page)).toContainText('Your browser did not open a tab for the preview.');
    await expect(page.getByLabel('Words')).toHaveValue('Wipe your feet.');
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(page.getByRole('status')).toContainText('Sign updated.');
});

test('two windows of one form each show their own words, and both can be saved', async ({ page, context }) => {
    await sign(page, 'Studio', false);
    await edit(page, 'Studio');
    const other = await context.newPage();
    await other.goto(page.url());
    await editorStands(other);
    await page.getByLabel('Words').fill('From one.');
    await expect((await preview(page)).getByText('From one.')).toBeVisible();
    await other.getByLabel('Words').fill('From the other.');
    await expect((await preview(other, 2)).getByText('From the other.')).toBeVisible();

    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(page.getByRole('status')).toContainText('Sign updated.');
    // The other form is one of the sign as it was, and is told so, as without any preview.
    await other.getByRole('button', { name: 'Update Sign' }).click();
    await expect(other.getByRole('alert').first()).toBeVisible();
});

test('nobody goes back to a preview once they are signed out', async ({ page }) => {
    await sign(page, 'Vault', false);
    await edit(page, 'Vault');
    await page.getByLabel('Words').fill('Nobody reads this.');
    const tab = await preview(page);
    const address = tab.url();
    await tab.goto('/');
    await page.goto('/admin');
    await page.getByRole('button', { name: 'Admin' }).click();
    await page.getByRole('button', { name: 'Log Out' }).click();
    await expect(page.getByLabel('Password')).toBeVisible();

    await tab.goBack();
    await expect(tab.getByLabel('Password')).toBeVisible();
    await expect(tab.getByText('Nobody reads this.')).toHaveCount(0);
    await tab.goto(address);
    await expect(tab).toHaveURL('/admin/login');
    // Signing in again leads to it, for whoever may see it.
    await tab.getByLabel('Email Address').fill('admin@example.test');
    await tab.getByLabel('Password').fill(PASSWORD);
    await tab.getByRole('button', { name: 'Log In' }).click();
    await expect(tab).toHaveURL(address);
    await expect(tab.getByText('Nobody reads this.')).toBeVisible();
});
