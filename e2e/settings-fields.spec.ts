// A settings screen with files of the library, and one with a choice that is searched for: the example site's "Letterhead" and
// "Phone". An editor has both, may not see the library, and finds every second person.

import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { choose, field, isDrawn, upload } from './from-library';
import { save } from './saves';

/** Names no other engine's run left behind: the files and the settings are kept while the server runs. */
const run = Date.now().toString(36);

async function signIn(page: Page, email = 'admin@example.test') {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Somebody else, in a browser of their own. */
async function another(page: Page, email: string): Promise<Page> {
    const other = await (await page.context().browser()!.newContext()).newPage();
    await signIn(other, email);

    return other;
}

/** Everything a script failed at, and every word of the browser's about something it refused. */
function errors(page: Page): string[] {
    const heard: string[] = [];
    page.on('pageerror', (error) => heard.push(String(error)));
    page.on('console', (message) => {
        if (message.type() === 'error' && /content security policy/i.test(message.text())) heard.push(message.text());
    });

    return heard;
}

const LETTERHEAD = '/admin/settings/letterhead';
const PHONE = '/admin/settings/phone';

const saved = (page: Page) => expect(page.locator('.notice-success')).toHaveText('Settings saved.');

/** Saves the screen, and gives the fields that were sent. */
async function saves(page: Page): Promise<Record<string, string>> {
    const sent = page.waitForRequest((request) => request.method() === 'PUT');
    await save(page, 'Save Changes');

    return (await sent).postDataJSON().values;
}

/** Opens the letterhead and waits for it to be drawn. */
async function openLetterhead(page: Page) {
    await page.goto(LETTERHEAD);
    await expect(page.getByLabel('Name')).toBeVisible();
}

/** Takes off what another engine's run may have left in a field for a file. */
async function empties(page: Page, label: string, [choosing, replacing, removing]: [string, string, string]) {
    const { button } = field(page, label);
    await expect(button(choosing).or(button(replacing))).toBeVisible();
    if (await button(removing).isVisible()) await button(removing).click();
    await expect(button(choosing)).toBeVisible();
}

/** Puts the letterhead as a test needs it, with `logo` chosen where it names one. */
async function letterhead(page: Page, logo?: string) {
    await openLetterhead(page);
    await page.getByLabel('Enclose a leaflet').uncheck();
    await empties(page, 'Logo', ['Set logo', 'Replace logo', 'Remove logo']);
    if (logo) await choose(page, 'Logo', 'Set logo', logo, 'Set logo');
    await saves(page);
    await openLetterhead(page);
}

/** Takes a file out of the library, in another tab. */
async function deletes(page: Page, name: string) {
    const other = await page.context().newPage();
    await other.goto(`/admin/files?s=${name}`);
    other.once('dialog', (dialog) => void dialog.accept());
    await other.getByLabel(`Select ${name}`).check();
    await other.getByLabel('Select bulk action').selectOption('delete');
    await other.getByRole('button', { name: 'Apply' }).click();
    await expect(other.getByText('File permanently deleted.')).toBeVisible();
    await other.close();
}

const first = (page: Page) => page.getByLabel('First', { exact: false }).and(page.locator('select'));
const then = (page: Page) => page.getByLabel('Then').and(page.locator('select'));
const said = (page: Page, key: string) => page.locator(`#field-${key}-search ~ .admin-lookup-said`);

/** Puts the phone as a test needs it. */
async function phone(page: Page, values: { first: string; then?: string }) {
    await page.goto(PHONE);
    for (const [name, key] of [
        ['First', 'first'],
        ['Then', 'then'],
    ] as const) {
        const person = values[key];
        const box = page.locator(`#field-${key}`);
        await expect(box).toBeVisible();
        if (person === undefined) {
            await box.selectOption('');
            continue;
        }
        await page.getByRole('searchbox', { name: `Search ${name}` }).fill(person);
        await page.keyboard.press('Enter');
        await expect(said(page, key)).toHaveText(/ found\.$/);
        await box.selectOption({ label: person });
    }
    await saves(page);
    await saved(page);
    await page.goto(PHONE);
    await expect(first(page)).toBeVisible();
}

/** What a choice shows as chosen: the text of the option the box stands on. */
const showing = (page: Page, key: string) =>
    page.locator(`#field-${key}`).evaluate((box: HTMLSelectElement) => box.selectedOptions[0]?.textContent ?? null);

test('a logo is chosen, stays while something else is wrong, is shown from another site, replaced and taken off', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await upload(page, `far-logo-${run}.png`, `flag-${run}.png`);
    await letterhead(page);
    // By a click in the menu: the picture comes from another site, so the page is loaded for it.
    await page.goto('/admin');
    const item = page.locator('#adminmenu > li').filter({ hasText: 'Letterhead' });
    await item.hover();
    await item.getByRole('link', { name: 'Letterhead', exact: true }).click();
    const logo = field(page, 'Logo');
    await expect(logo.button('Set logo')).toBeVisible();
    await expect(logo.button('Remove logo')).toHaveCount(0);
    await choose(page, 'Logo', 'Set logo', `far-logo-${run}`, 'Set logo');
    await expect.poll(() => isDrawn(logo.picture)).toBe(true);

    // The name is missing, and the logo is still the one that was chosen.
    await page.getByLabel('Name').fill('');
    await saves(page);
    await expect(page.getByText('Name is required.')).toBeVisible();
    await expect(logo.picture).toBeVisible();
    await page.getByLabel('Name').fill(`House ${run}`);
    const sent = await saves(page);
    expect(Object.keys(sent).sort()).toEqual(['encloses', 'ink', 'logo', 'name']);
    await saved(page);
    await expect.poll(() => isDrawn(logo.picture)).toBe(true);

    // Shown from what is stored. Saved without a touch it isn't sent, and stays.
    await openLetterhead(page);
    await expect(logo.picture).toHaveAttribute('alt', new RegExp(`far-logo-${run}`));
    await expect.poll(() => isDrawn(logo.picture)).toBe(true);
    expect(Object.keys(await saves(page)).sort()).toEqual(['encloses', 'ink', 'name']);
    await openLetterhead(page);
    await choose(page, 'Logo', 'Replace logo', `flag-${run}`, 'Set logo');
    await saves(page);
    await openLetterhead(page);
    await expect(logo.picture).toHaveAttribute('alt', new RegExp(`flag-${run}`));
    await logo.button('Remove logo').click();
    expect((await saves(page)).logo).toBe('');
    await openLetterhead(page);
    await expect(logo.button('Set logo')).toBeVisible();
    await expect(logo.picture).toHaveCount(0);
    expect(heard).toEqual([]);
});

test('a file that shows for a choice is wanted only then, and the server says at its field what is wrong', async ({ page }) => {
    await signIn(page);
    await upload(page, `leaflet-${run}.pdf`, `gone-${run}.pdf`);
    await letterhead(page);
    const leaflet = field(page, 'Leaflet');
    await expect(leaflet.all).toBeHidden();
    await page.getByLabel('Enclose a leaflet').check();
    await empties(page, 'Leaflet', ['Select', 'Replace', 'Remove']);
    await saves(page);
    await expect(page.getByText('Leaflet is required.')).toBeVisible();
    // Whoever types is led to what is wrong.
    await expect(leaflet.button('Select')).toBeFocused();

    // It goes from the library before the screen is saved.
    await choose(page, 'Leaflet', 'Select', `gone-${run}`, 'Select');
    await deletes(page, `gone-${run}`);
    await saves(page);
    await expect(page.getByRole('alert').filter({ hasText: 'Choose a file for Leaflet from the library.' })).toBeVisible();
    await choose(page, 'Leaflet', 'Replace', `leaflet-${run}`, 'Select');
    await saves(page);
    await saved(page);
    await openLetterhead(page);
    await expect(leaflet.all.getByRole('link', { name: `leaflet-${run}.pdf` })).toBeVisible();
});

test('a picture that is gone is said to be, stays while somebody saves something else, and can be taken off', async ({ page }) => {
    await signIn(page);
    await upload(page, `lost-${run}.png`);
    await letterhead(page, `lost-${run}`);
    await deletes(page, `lost-${run}`);
    await openLetterhead(page);
    const gone = page.getByText("The picture that was chosen here is gone, or it isn't shown to you.");
    await expect(gone).toBeVisible();
    await page.getByLabel('Name').fill(`Still ${run}`);
    expect(Object.keys(await saves(page)).sort()).toEqual(['encloses', 'ink', 'name']);
    await openLetterhead(page);
    await expect(page.getByLabel('Name')).toHaveValue(`Still ${run}`);
    await expect(gone).toBeVisible();

    await page.getByRole('button', { name: 'Remove logo' }).click();
    await expect(gone).toHaveCount(0);
    await expect(field(page, 'Logo').button('Set logo')).toBeFocused();
    expect((await saves(page)).logo).toBe('');
    await openLetterhead(page);
    await expect(field(page, 'Logo').button('Set logo')).toBeVisible();
    await expect(gone).toHaveCount(0);
});

test('whoever may not see the library has the words, and the logo stays when they save', async ({ page }) => {
    await signIn(page);
    await upload(page, `kept-${run}.png`);
    await letterhead(page, `kept-${run}`);
    const cara = await another(page, 'cara@example.test');
    const document = (await cara.request.get(LETTERHEAD)).text();
    expect(await document).not.toMatch(/"logo"|"leaflet"|kept-|media\.js|admin\/files/);
    await openLetterhead(cara);
    await expect(cara.getByText('Logo', { exact: true })).toHaveCount(0);
    await cara.getByLabel('Enclose a leaflet').check();
    await expect(cara.getByText('Leaflet', { exact: true })).toHaveCount(0);
    await cara.getByLabel('Name').fill(`Cara's ${run}`);
    await saves(cara);
    await saved(cara);
    await cara.context().close();

    await openLetterhead(page);
    await expect(page.getByLabel('Name')).toHaveValue(`Cara's ${run}`);
    await expect(field(page, 'Logo').picture).toHaveAttribute('alt', new RegExp(`kept-${run}`));
});

test('somebody is found among three hundred, with the keys alone, and only what was changed is sent', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await phone(page, { first: 'Ada Allen' });
    const asked: string[] = [];
    page.on('request', (request) => {
        const url = new URL(request.url());
        if (url.searchParams.has('lookup')) asked.push(url.pathname + url.search);
    });
    expect([await showing(page, 'first'), await showing(page, 'then')]).toEqual(['Ada Allen', '—']);
    // What has to be chosen no longer offers "none".
    await expect(first(page).locator('option', { hasText: '—' })).toHaveCount(0);

    const search = page.getByRole('searchbox', { name: 'Search Then' });
    await search.focus();
    await page.keyboard.type('  hopper ');
    await expect(said(page, 'then')).toHaveText(/^\d+ found\.$/);
    expect(asked).toEqual([`${PHONE}?lookup=then&s=hopper`]);
    // Enter searches at once and saves nothing.
    await search.press('ControlOrMeta+a');
    await page.keyboard.type('grace hopper');
    await page.keyboard.press('Enter');
    await expect(said(page, 'then')).toHaveText('1 found.');
    expect(asked.slice(1)).toEqual([`${PHONE}?lookup=then&s=grace+hopper`]);
    expect(await showing(page, 'then')).toBe('—');
    await page.keyboard.press('Tab');
    await expect(then(page)).toBeFocused();
    await page.keyboard.type('Grace');
    expect(await showing(page, 'then')).toBe('Grace Hopper');
    // The choice stays on the list whatever is looked for next, and so does what was typed.
    await search.fill('nobody of this name');
    await expect(said(page, 'then')).toHaveText('Nothing found.');
    expect(await showing(page, 'then')).toBe('Grace Hopper');
    await search.fill('');
    await expect(said(page, 'then')).toHaveText('');
    await expect(then(page).locator('option')).toHaveCount(102);
    await page.getByRole('button', { name: 'Save Changes' }).focus();
    const sent = page.waitForRequest((request) => request.method() === 'PUT');
    await page.keyboard.press('Enter');
    expect(Object.keys((await sent).postDataJSON().values)).toEqual(['then']);
    await saved(page);
    await page.goto(PHONE);
    await expect.poll(() => showing(page, 'then')).toBe('Grace Hopper');
    // Set to somebody else and back: nothing was changed.
    await first(page).selectOption({ index: 1 });
    await first(page).selectOption({ label: 'Ada Allen' });
    expect(await saves(page)).toEqual({});
    expect(heard).toEqual([]);
});

test('a searched choice says its name, what it is for and what is wrong to whoever listens', async ({ page }) => {
    await signIn(page);
    await phone(page, { first: 'Ada Allen' });
    await expect(page.locator('#field-first').locator('xpath=ancestor::tr')).toMatchAriaSnapshot(`
        - text: First (required)
        - searchbox "Search First"
        - combobox "First (required)"
    `);
    await expect(then(page)).toHaveAccessibleDescription('Whose phone rings when nobody has answered for half a minute.');
    await expect(page.getByRole('searchbox', { name: 'Search Then' })).toHaveAttribute('aria-controls', 'field-then');
    await expect(said(page, 'then')).toHaveAttribute('aria-live', 'polite');

    // The server's word on a choice that isn't one, as when they were taken off the list meanwhile.
    await then(page).evaluate((box: HTMLSelectElement) => {
        box.append(new Option('Nobody', '987654'));
        box.value = '987654';
        box.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(await saves(page)).toEqual({ then: '987654' });
    await expect(page.getByText('Choose one of the options for Then.')).toBeVisible();
    await expect(then(page)).toHaveAttribute('aria-invalid', 'true');
    await expect(then(page)).toHaveAccessibleDescription(
        'Choose one of the options for Then. Whose phone rings when nobody has answered for half a minute.',
    );
    await expect(then(page)).toBeFocused();
});

test('who was chosen is not told to somebody who would not find them, and stays', async ({ page }) => {
    await signIn(page);
    // The first of all, who isn't in the phone book.
    await phone(page, { first: 'Ada Allen', then: 'Ada Bartik' });
    const cara = await another(page, 'cara@example.test');
    await cara.goto(PHONE);
    await expect.poll(() => showing(cara, 'first')).toBe("A choice that isn't in your list");
    expect(await showing(cara, 'then')).toBe('Ada Bartik');
    expect(await cara.content()).not.toContain('Ada Allen');
    await cara.getByRole('searchbox', { name: 'Search First' }).fill('ada allen');
    await expect(said(cara, 'first')).toHaveText('Nothing found.');
    // She changes the other one, and looks at the first without choosing.
    await then(cara).selectOption('');
    expect(await saves(cara)).toEqual({ then: '' });
    await saved(cara);
    await page.goto(PHONE);
    await expect.poll(() => showing(page, 'first')).toBe('Ada Allen');
    expect(await showing(page, 'then')).toBe('—');

    // Somebody whom she finds takes their place.
    await cara.goto(PHONE);
    await expect(first(cara)).toBeVisible();
    await first(cara).selectOption({ label: 'Ada Bartik' });
    expect(await saves(cara)).toEqual({ first: '2' });
    await saved(cara);
    await expect(first(cara).locator('option', { hasText: "isn't in your list" })).toHaveCount(0);
    await cara.context().close();
    await page.goto(PHONE);
    await expect.poll(() => showing(page, 'first')).toBe('Ada Bartik');
});

test('a search that fails, a late answer and names with marks in them do no harm', async ({ page }) => {
    const heard = errors(page);
    await signIn(page);
    await phone(page, { first: 'Ada Allen' });
    const search = page.getByRole('searchbox', { name: 'Search Then' });
    const failed = 'The search could not be run. Reload the page and try again.';
    let answer: { status: number; body: string } = { status: 500, body: 'No.' };
    await page.route(/lookup=then/, (route) => route.fulfill({ ...answer, contentType: 'application/json' }));
    const wrong = [
        answer,
        { status: 401, body: '{"message":"Unauthenticated."}' },
        { status: 200, body: '<!doctype html>' },
        { status: 200, body: '{"0":["1","A"]}' },
        { status: 200, body: '[["1","A","B"]]' },
        { status: 200, body: '[[1,"A"]]' },
    ];
    for (const [at, one] of wrong.entries()) {
        answer = one;
        await search.fill(`wrong ${at}`);
        await search.press('Enter');
        await expect(said(page, 'then'), one.body).toHaveText(failed);
        answer = { status: 200, body: '[["7","Only One"]]' };
        await search.fill(`right ${at}`);
        await search.press('Enter');
        await expect(said(page, 'then')).toHaveText('1 found.');
    }
    const name = '<img src=x onerror="window.ran=1"> & "friends"';
    answer = { status: 200, body: JSON.stringify([['8', name]]) };
    await search.fill('marks');
    await search.press('Enter');
    await expect(then(page).locator('option').last()).toHaveText(name);
    await then(page).selectOption('8');
    expect(await showing(page, 'then')).toBe(name);
    expect(await page.evaluate(() => (window as { ran?: number }).ran)).toBeUndefined();
    await page.unroute(/lookup=then/);

    // The first answer comes after the second one, and is nobody's any more.
    let letGo = () => {};
    const held = new Promise<void>((resolve) => (letGo = resolve));
    await page.route(/s=slow/, async (route) => {
        await held;
        await route.fulfill({ status: 200, contentType: 'application/json', body: '[["9","Slow One"]]' }).catch(() => undefined);
    });
    const slow = page.waitForRequest(/s=slow/);
    await search.fill('slow');
    await search.press('Enter');
    await slow;
    await search.fill('grace hopper');
    await search.press('Enter');
    await expect(said(page, 'then')).toHaveText('1 found.');
    letGo();
    await page.waitForTimeout(300);
    await expect(then(page).locator('option', { hasText: 'Slow One' })).toHaveCount(0);
    await expect(said(page, 'then')).toHaveText('1 found.');
    expect(heard).toEqual([]);
});

test('what draws these fields is fetched by the screens that have one, in one go, and by no other', async ({ page }) => {
    await signIn(page);
    const fetched: string[] = [];
    page.on('request', (request) => {
        const file = /^\/vendor\/admin\/(settings|panels|media)\.js$/.exec(new URL(request.url()).pathname);
        if (file) fetched.push(file[1]!);
    });
    await page.goto('/admin/settings/reminders');
    await expect(page.getByLabel('Remind about old drafts')).toBeVisible();
    expect(fetched).toEqual(['panels']);
    fetched.length = 0;
    await page.goto(PHONE);
    await expect(first(page)).toBeVisible();
    expect(fetched).toEqual(['settings']);
    fetched.length = 0;
    await page.goto(LETTERHEAD);
    await expect(field(page, 'Logo').button('Set logo').or(field(page, 'Logo').button('Replace logo'))).toBeVisible();
    expect(fetched).toEqual(['settings', 'media']);
});

test('without the script that draws files the screen says the rest and loses nothing', async ({ page }) => {
    await signIn(page);
    await upload(page, `safe-${run}.png`);
    await letterhead(page, `safe-${run}`);
    await page.route('**/vendor/admin/media.js*', (route) => route.abort());
    await openLetterhead(page);
    await page.getByLabel('Name').fill(`Safe ${run}`);
    await saves(page);
    await saved(page);
    await page.unroute('**/vendor/admin/media.js*');
    await openLetterhead(page);
    await expect(page.getByLabel('Name')).toHaveValue(`Safe ${run}`);
    await expect(field(page, 'Logo').picture).toHaveAttribute('alt', new RegExp(`safe-${run}`));
});

test('both screens fit a phone', async ({ page }) => {
    await signIn(page);
    await upload(page, `wide-${run}.png`);
    await letterhead(page, `wide-${run}`);
    await page.setViewportSize({ width: 390, height: 844 });
    for (const [path, drawn] of [
        [LETTERHEAD, field(page, 'Logo').picture],
        [PHONE, first(page)],
    ] as const) {
        await page.goto(path);
        await expect(drawn).toBeVisible();
        expect(await page.evaluate(() => document.documentElement.scrollWidth), path).toBeLessThanOrEqual(390);
    }
});
