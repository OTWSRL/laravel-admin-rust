import { expect, test, type Browser, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { merge, type Drawn } from '../resources/js/meanwhile';
import type { FormField } from '../resources/js/types';
import { LAST_GENRES } from './genres';
import { editorStands } from './still';

/**
 * Two people at one record. Whoever saves second goes on with what they typed, in the form of the record as it is by then, and is
 * asked before it is saved over what the other one changed as well. The second person is one: with an account and a browser's
 * session of their own.
 */

/** Names no other engine's run left behind: the records are kept while the server runs. */
const run = Date.now().toString(36);
const MIA = `mia-${run}@example.test`;
const LOST = 'The changes you made will be lost if you navigate away from this page.';
const HERS = 'Somebody else changed this as well. What you see here is yours.';
const question = (what: string) => `Somebody else changed ${what} as well. Save yours in their place?`;
const refusal = (noun: string) => `Somebody else saved this ${noun} after you opened it, so yours isn't saved yet.`;

const heading = (page: Page, name: string) => page.getByRole('heading', { name, level: 1 });
const menu = (page: Page, name: string) => page.getByRole('navigation', { name: 'Main menu' }).getByRole('link', { name, exact: true }).first();
const refused = (page: Page) => page.getByRole('alert').filter({ hasText: 'Somebody else saved this' });
const title = (page: Page) => page.getByLabel('Title');
const text = (page: Page) => page.locator('iframe').contentFrame().locator('body');
const status = (page: Page) => page.getByLabel('Status');
/** On a screen laid out like that of a post it says no more than that. */
const update = (page: Page) => page.getByRole('button', { name: /^Update( \w+)?$/ });

async function signIn(page: Page, email = 'admin@example.test') {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(heading(page, 'Dashboard')).toBeVisible();
}

/** Sends a change without any form. */
async function send(page: Page, method: string, path: string, body: object) {
    const answer = await page.evaluate(
        async ([method, path, body]) => {
            const token = decodeURIComponent(/XSRF-TOKEN=([^;]+)/.exec(document.cookie)?.[1] ?? '');
            const headers = { 'Content-Type': 'application/json', 'X-XSRF-TOKEN': token };

            return (await fetch(path, { method, redirect: 'manual', headers, body: JSON.stringify(body) })).type;
        },
        [method, path, body] as const,
    );
    expect(answer).toBe('opaqueredirect');
}

/** What was asked, by the page itself or by the browser. The answer is no, until a test says otherwise. */
function questions(page: Page) {
    const heard = { asked: [] as string[], yes: false };
    page.on('dialog', (dialog) => {
        heard.asked.push(dialog.type() === 'beforeunload' ? 'the browser' : dialog.message());
        void (heard.yes ? dialog.accept() : dialog.dismiss());
    });

    return heard;
}

/** The saves that two people's pages sent, as they were answered: who, and the mark of the record as their form showed it. */
function saves(people: Record<string, Page>) {
    const made: { who: string; seen: string }[] = [];
    for (const [who, page] of Object.entries(people)) {
        page.on('response', (response) => {
            const asked = response.request();
            if (asked.method() === 'PUT') made.push({ who, seen: (asked.postDataJSON() as { seen: string }).seen });
        });
    }

    return made;
}

/** That both had the record open as one and the same, and that Mia's save of it came before Ada's. */
function expectTheyMet(made: ReturnType<typeof saves>) {
    expect(made.map(({ who }) => who)).toEqual(['Mia', 'Ada']);
    expect(made[0]!.seen).toBeTruthy();
    expect(made[1]!.seen).toBe(made[0]!.seen);
}

/** Ada's page, and Mia's in a session of her own. Both are signed in. */
async function both(ada: Page, browser: Browser, baseURL: string | undefined) {
    const mia = await (await browser.newContext({ baseURL })).newPage();
    await signIn(ada);
    await signIn(mia, MIA);

    return mia;
}

/** Adds a record, and opens it for both. Answers the address of its form. */
async function openForBoth(people: Page[], list: string, name: string, values: Record<string, string>, ready: (page: Page) => Promise<unknown>) {
    await send(people[0]!, 'POST', `/admin/${list}`, { values });
    for (const page of people) {
        await page.goto(`/admin/${list}`);
        await page.getByRole('link', { name: `Edit ${name}`, exact: true }).click();
        await ready(page);
    }

    return new URL(people[0]!.url()).pathname;
}

const noteOf = (name: string, more: Record<string, string> = {}) => ({ title: name, body: '<p>As it was.</p>', status: 'published', at: '', owner: '', ...more });

/** A note that both have open. */
async function note(people: Page[], name: string, more: Record<string, string> = {}, says = 'As it was.') {
    return openForBoth(people, 'notes', name, noteOf(name, more), async (page) => {
        await expect(title(page)).toHaveValue(name);
        await expect(text(page)).toContainText(says);
    });
}

async function save(page: Page, noun = 'Note') {
    await update(page).click();
    await expect(page.getByRole('status')).toHaveText(`${noun} updated.`);
}

test.beforeAll(async ({ browser, baseURL }) => {
    const page = await (await browser.newContext({ baseURL })).newPage();
    await signIn(page);
    await page.goto('/admin/users/new');
    await page.getByLabel('Name').fill(`Mia ${run}`);
    await page.getByLabel('Email').fill(MIA);
    await page.locator('#field-role').selectOption({ label: 'Administrator' });
    await page.locator('#field-password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.getByRole('status')).toHaveText('User added.');
    await page.context().close();
});

test.afterAll(async ({ browser, baseURL }) => {
    const page = await (await browser.newContext({ baseURL })).newPage();
    await signIn(page);
    await page.goto(`/admin/users?s=${MIA}`);
    await page.getByLabel(`Select Mia ${run}`).check();
    await page.getByLabel('Select bulk action').selectOption('delete');
    await page.getByRole('button', { name: 'Apply' }).click();
    await page.getByRole('button', { name: 'Confirm Deletion' }).click();
    await expect(page.getByRole('status')).toHaveText('1 user deleted.');
    await page.context().close();
});

test('two people who changed different fields keep both changes, and nobody is asked anything', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const name = `Apart ${run}`;
    const form = await note([page, mia], name);
    const made = saves({ Ada: page, Mia: mia });

    await text(mia).click();
    await mia.keyboard.type(' Mia was here.');
    await save(mia);
    await title(page).fill(`${name}, by Ada`);
    await update(page).click();
    await expect(refused(page)).toContainText(`${refusal('note')} What you typed is still here.`);
    expectTheyMet(made);

    // The form is the record's as it is now, with her own title in it.
    await expect(title(page)).toHaveValue(`${name}, by Ada`);
    await expect(text(page)).toContainText('Mia was here.');
    await expect(page.getByText(HERS)).toHaveCount(0);
    const now = page.getByRole('link', { name: 'See it as it is now' });
    await expect(now).toHaveAttribute('href', form);
    await expect(now).toHaveAttribute('target', '_blank');

    // Nothing of hers is saved yet, so leaving asks.
    await menu(page, 'Tasks').click();
    await expect.poll(() => heard.asked).toEqual([LOST]);
    heard.asked.length = 0;

    await save(page);
    expect(heard.asked).toEqual([]);
    await expect(refused(page)).toHaveCount(0);
    await mia.goto(form);
    await expect(title(mia)).toHaveValue(`${name}, by Ada`);
    await expect(text(mia)).toContainText('Mia was here.');
    await mia.context().close();
});

test('whoever changed the same field is asked before it is saved over what the other one wrote', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const name = `Same ${run}`;
    const form = await note([page, mia], name);
    const made = saves({ Ada: page, Mia: mia });

    await title(mia).fill(`${name}, by Mia`);
    await text(mia).click();
    await mia.keyboard.type(' Mia was here.');
    await save(mia);
    await title(page).fill(`${name}, by Ada`);
    await text(page).click();
    await page.keyboard.type(' Ada was here.');
    await update(page).click();
    await expect(refused(page)).toBeVisible();
    expectTheyMet(made);
    await expect(title(page)).toHaveValue(`${name}, by Ada`);
    await expect(title(page)).toHaveAccessibleDescription(HERS);
    await expect(text(page)).toContainText('Ada was here.');
    await expect(text(page)).not.toContainText('Mia was here.');
    await expect(page.getByText(HERS)).toHaveCount(2);

    // A no sends nothing.
    await update(page).click();
    await expect.poll(() => heard.asked).toEqual([question('Title and Body')]);
    expect(made).toHaveLength(2);

    // One that is set to what stands there now is not asked about any more.
    await title(page).fill(`${name}, by Mia`);
    await expect(page.getByText(HERS)).toHaveCount(1);
    heard.asked.length = 0;
    heard.yes = true;
    await save(page);
    expect(heard.asked).toEqual([question('Body')]);
    await mia.goto(form);
    await expect(title(mia)).toHaveValue(`${name}, by Mia`);
    await expect(text(mia)).toContainText('Ada was here.');
    await mia.context().close();
});

test('a choice that both found by searching stands there by its name', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const form = await note([page, mia], `Whose ${run}`);
    const made = saves({ Ada: page, Mia: mia });
    /** Chooses somebody who isn't among the hundred that the form came with. */
    const gives = async (page: Page, name: string) => {
        const search = page.getByRole('searchbox', { name: 'Search Owner' });
        const owner = page.locator('#field-owner');
        await expect(owner.locator('option', { hasText: name })).toHaveCount(0);
        await search.fill(name);
        await search.press('Enter');
        await expect(page.locator('.admin-lookup-said')).toHaveText(/ found\.$/);
        await owner.selectOption({ label: name });
        // The list that had the name in it is gone.
        await search.fill('');
        await search.press('Enter');
        await expect(page.locator('.admin-lookup-said')).toHaveText('');
    };
    const owner = (page: Page) => page.locator('#field-owner option:checked');

    await gives(mia, 'Hedy Lamarr');
    await save(mia);
    await gives(page, 'Grace Hopper');
    await update(page).click();
    await expect(refused(page)).toBeVisible();
    expectTheyMet(made);
    await expect(owner(page)).toHaveText('Grace Hopper');
    await expect(page.locator('#field-owner')).toHaveAccessibleDescription(HERS);
    // Whom Mia chose is there to be chosen, by name too.
    await expect(page.locator('#field-owner option', { hasText: 'Hedy Lamarr' })).toHaveCount(1);

    heard.yes = true;
    await save(page);
    expect(heard.asked).toEqual([question('Owner')]);
    await expect(owner(page)).toHaveText('Grace Hopper');
    await mia.goto(form);
    await expect(owner(mia)).toHaveText('Grace Hopper');
    await mia.context().close();
});

test('a choice that goes on with the field it shows for has its name still', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const name = `Kept by ${run}`;
    const values = { room: name, words: 'Knock first.', notes: '', hangs: '1', keeper: '113' };
    const keeper = (page: Page) => page.locator('#field-keeper option:checked');
    await openForBoth([page, mia], 'signs', name, values, (page) => expect(keeper(page)).toHaveText('Grace Hopper'));
    const made = saves({ Ada: page, Mia: mia });

    const search = mia.getByRole('searchbox', { name: 'Search Looks after it' });
    await search.fill('Hedy Lamarr');
    await search.press('Enter');
    await expect(mia.locator('.admin-lookup-said')).toHaveText(/ found\.$/);
    await mia.locator('#field-keeper').selectOption({ label: 'Hedy Lamarr' });
    await update(mia).click();
    await expect(mia.getByRole('status')).toContainText('Sign updated.');
    // Whether a sign hangs and who looks after it are one thing: Ada's form goes on with what it had of both.
    await page.getByLabel('Hangs').uncheck();
    await update(page).click();
    await expect(refused(page)).toBeVisible();
    expectTheyMet(made);
    await page.getByLabel('Hangs').check();
    await expect(keeper(page)).toHaveText('Grace Hopper');
    await expect(page.locator('#field-keeper option', { hasText: 'Hedy Lamarr' })).toHaveCount(1);
    await mia.context().close();
});

test('a text that the editor writes in its own way is nobody’s change', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const name = `Tidied ${run}`;
    // Written by something else: the editor has other ways with it.
    const form = await note([page, mia], name, { body: '<P>One<br>two &nbsp;three</P>\n\n<div><b>four</b></div><p></p>' }, 'four');
    const made = saves({ Ada: page, Mia: mia });

    await text(mia).getByText('four').click();
    await mia.keyboard.type(' or five');
    await save(mia);
    // She looks at the text and changes the title.
    await text(page).getByText('four').click();
    await title(page).fill(`${name}, by Ada`);
    await update(page).click();
    await expect(refused(page)).toBeVisible();
    expectTheyMet(made);
    await expect(text(page)).toContainText('or five');
    await save(page);
    expect(heard.asked).toEqual([]);
    await mia.goto(form);
    await expect(title(mia)).toHaveValue(`${name}, by Ada`);
    await expect(text(mia)).toContainText('or five');
    await mia.context().close();
});

test('a field goes on asking through another refusal and another save', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const name = `Again ${run}`;
    const form = await note([page, mia], name);
    const made = saves({ Ada: page, Mia: mia });
    await title(mia).fill(`${name}, by Mia`);
    await save(mia);
    await title(page).fill(`${name}, by Ada`);
    await update(page).click();
    await expect(refused(page)).toBeVisible();
    expectTheyMet(made);

    // Something is wrong with the form, and she hasn't said a word to the question.
    heard.yes = true;
    const at = page.getByLabel('Publish on');
    await page.route(form, async (route) => {
        // The browser's own box takes no such date.
        const sent = route.request().postDataJSON() as { values: Record<string, string> };
        await route.continue({ postData: JSON.stringify({ ...sent, values: { ...sent.values, at: 'no date' } }) });
    });
    await update(page).click();
    await expect(page.locator('#field-at-error')).toBeVisible();
    await page.unroute(form);
    expect(heard.asked).toEqual([question('Title')]);
    await expect(at).toHaveValue('');
    await expect(page.getByText(HERS)).toHaveCount(1);

    // Mia saves once more, and leaves the title alone.
    await text(mia).click();
    await mia.keyboard.type(' Mia was here.');
    await save(mia);
    await update(page).click();
    await expect(refused(page)).toBeVisible();
    expect(made.map(({ who }) => who)).toEqual(['Mia', 'Ada', 'Ada', 'Mia', 'Ada']);
    await expect(text(page)).toContainText('Mia was here.');
    await expect(title(page)).toHaveValue(`${name}, by Ada`);
    await expect(title(page)).toHaveAccessibleDescription(HERS);
    heard.asked.length = 0;
    await save(page);
    expect(heard.asked).toEqual([question('Title')]);

    // It is saved, so the next one is a save like any other.
    heard.asked.length = 0;
    await title(page).fill(`${name}, by Ada again`);
    await save(page);
    expect(heard.asked).toEqual([]);
    await mia.context().close();
});

test('a form that is set to what stands there now is left and saved without a word more', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const made = saves({ Ada: page, Mia: mia });
    const away = async () => {
        await menu(page, 'Tasks').click();
        await expect(heading(page, 'Tasks')).toBeVisible();
    };
    for (const then of ['left', 'saved']) {
        const name = `Given way, ${then} ${run}`;
        made.length = 0;
        await note([page, mia], name);
        await title(mia).fill(`${name}, by Mia`);
        await save(mia);
        await title(page).fill(`${name}, by Ada`);
        await update(page).click();
        await expect(refused(page)).toBeVisible();
        expectTheyMet(made);
        await title(page).fill(`${name}, by Mia`);
        await expect(page.getByText(HERS)).toHaveCount(0);
        if (then === 'saved') {
            await save(page);
            await expect(page.getByRole('link', { name: 'See it as it is now' })).toHaveCount(0);
        }
        await away();
    }
    expect(heard.asked).toEqual([]);
    await mia.context().close();
});

test('what belongs together stays together: a status and its date, and what a package keeps in one box', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const name = `Together ${run}`;
    const form = await note([page, mia], name, { status: 'draft' });
    const made = saves({ Ada: page, Mia: mia });
    const sources = (of: Page) => of.getByRole('group', { name: 'Sources' });

    // The one publishes it, while the other gives the draft a date.
    await sources(mia).getByLabel('Pages read').fill('12');
    await mia.getByRole('button', { name: 'Publish', exact: true }).click();
    await expect(mia.getByRole('status')).toHaveText('Note published.');
    await page.getByLabel('Publish on').fill('2031-05-04T10:30');
    await sources(page).getByLabel('Links').fill('https://example.test/a');
    await page.getByRole('button', { name: 'Save Draft' }).click();
    await expect(refused(page)).toBeVisible();
    expectTheyMet(made);

    // Her date goes with her status, and her links with the pages as she left them.
    await expect(status(page)).toHaveValue('draft');
    await expect(page.getByLabel('Publish on')).toHaveValue('2031-05-04T10:30');
    await expect(sources(page).getByLabel('Links')).toHaveValue('https://example.test/a');
    await expect(sources(page).getByLabel('Pages read')).toHaveValue('');
    await expect(page.getByText(HERS)).toHaveCount(2);
    heard.yes = true;
    await save(page);
    expect(heard.asked).toEqual([question('Status and Sources')]);
    await mia.goto(form);
    await expect(status(mia)).toHaveValue('draft');
    await expect(sources(mia).getByLabel('Links')).toHaveValue('https://example.test/a');
    await expect(sources(mia).getByLabel('Pages read')).toHaveValue('');
    await mia.context().close();
});

test('what the form doesn’t take any more is named, and everything else is still there', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const [name, genre] = [`Marked ${run}`, `Gothic ${run}`];
    await send(page, 'POST', '/admin/genres', { values: { name: genre, under: '' } });
    const values = { title: name, address: 'https://example.test/', topics: '', tags: '', genres: '' };
    const form = await openForBoth([page, mia], 'bookmarks', name, values, (page) => expect(page.getByLabel(genre)).toBeVisible());
    const made = saves({ Ada: page, Mia: mia });
    await page.getByLabel(genre).check();
    await page.getByLabel('Address').fill('https://example.test/ada');

    // The genre goes, and the bookmark is saved without it.
    mia.on('dialog', (dialog) => void dialog.accept());
    await mia.goto(LAST_GENRES);
    const row = mia.getByRole('row').filter({ hasText: genre });
    await row.hover();
    await row.getByRole('button', { name: 'Delete' }).click();
    await expect(row).toHaveCount(0);
    await mia.goto(form);
    await title(mia).fill(`${name}, by Mia`);
    await save(mia, 'Bookmark');

    await update(page).click();
    await expect(refused(page)).toContainText(
        "What you typed or chose in Genres can't be kept: this form doesn't take it any more. Everything else is still here.",
    );
    expectTheyMet(made);
    await expect(page.getByLabel(genre)).toHaveCount(0);
    await expect(page.getByLabel('Address')).toHaveValue('https://example.test/ada');
    await expect(title(page)).toHaveValue(`${name}, by Mia`);
    await save(page, 'Bookmark');
    expect(heard.asked).toEqual([]);
    await mia.context().close();
});

test('what was typed is kept at once where the form is kept at all, and one notice leads to the comparison', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const name = `Hall ${run}`;
    const words = (of: Page) => of.getByLabel('Words');
    const form = await openForBoth([page, mia], 'signs', name, { room: name, words: 'Knock first.', notes: '' }, async (page) => {
        await expect(words(page)).toHaveValue('Knock first.');
        await editorStands(page);
    });
    const made = saves({ Ada: page, Mia: mia });
    const kept: string[] = [];
    page.on('request', (request) => {
        if (request.url().endsWith('/autosave')) kept.push((request.postDataJSON() as { values: { words: string } }).values.words);
    });
    await words(mia).fill('Knock, says Mia.');
    await save(mia, 'Sign');
    await words(page).fill('Knock, says Ada.');
    await update(page).click();
    await expect(refused(page)).toContainText(`${refusal('sign')} What you typed is still here.`);
    expectTheyMet(made);
    const compares = refused(page).getByRole('link');
    await expect(compares).toHaveText('Compare the two (opens in a new tab)');
    expect(kept).toEqual(['Knock, says Ada.']);
    await expect(page.getByText('There is an autosave')).toHaveCount(0);
    await expect(page.locator('.notice')).toHaveCount(1);

    const opened = page.context().waitForEvent('page');
    await compares.click();
    const comparison = await opened;
    await expect(comparison).toHaveURL(`${form.replace(/edit$/, 'revisions')}?revision=autosave`);
    for (const said of ['Knock, says Mia.', 'Knock, says Ada.']) await expect(comparison.getByRole('main')).toContainText(said);
    await comparison.close();
    await mia.context().close();
});

test('a form that was refused so has one notice, also where another window kept words since', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const name = `Stairs ${run}`;
    const values = { room: name, words: 'Knock first.', notes: '' };
    const form = await openForBoth([page, mia], 'signs', name, values, async (page) => {
        await expect(page.getByLabel('Words')).toHaveValue('Knock first.');
        await editorStands(page);
    });
    await mia.getByLabel('Words').fill('Knock, says Mia.');
    await save(mia, 'Sign');
    const kept = await page.evaluate(
        async ([path, values]) => {
            const token = decodeURIComponent(/XSRF-TOKEN=([^;]+)/.exec(document.cookie)?.[1] ?? '');
            const headers = { Accept: 'application/json', 'Content-Type': 'application/json', 'X-XSRF-TOKEN': token };

            return (await fetch(path, { method: 'POST', headers, body: JSON.stringify({ values }) })).status;
        },
        [form.replace(/edit$/, 'autosave'), { ...values, words: 'Knock, says her other window.' }] as const,
    );
    expect(kept).toBe(200);
    // This change is in no autosave.
    await page.getByLabel('Hangs').check();
    await update(page).click();
    await expect(refused(page).getByRole('link')).toHaveText('See it as it is now (opens in a new tab)');
    await expect(page.getByLabel('Hangs')).toBeChecked();
    await expect(page.locator('.notice')).toHaveCount(1);
    page.once('dialog', (dialog) => void dialog.accept());
    await page.reload();
    await expect(page.getByText('There is an autosave')).toBeVisible();
    await mia.context().close();
});

test('a form whose record is gone stays as it was typed, and says so', async ({ page, browser, baseURL }) => {
    const mia = await both(page, browser, baseURL);
    const heard = questions(page);
    const name = `Shelf ${run}`;
    const field = (of: Page) => of.getByLabel('Name (required)');
    const form = await openForBoth([page, mia], 'shelves', name, { name, room: '', note: '' }, (page) => expect(field(page)).toHaveValue(name));
    await field(page).fill(`${name}, by Ada`);
    mia.on('dialog', (dialog) => void dialog.accept());
    await mia.getByRole('button', { name: 'Delete', exact: true }).click();
    await expect(heading(mia, 'Shelves')).toBeVisible();

    await update(page).click();
    await expect(page.locator('.lost').getByRole('alert')).toContainText(
        "This shelf isn't there any more, so nothing was saved. What you typed is still here: copy it before you leave this page.",
    );
    await expect(page).toHaveURL(form);
    await expect(field(page)).toHaveValue(`${name}, by Ada`);
    await menu(page, 'Tasks').click();
    await expect.poll(() => heard.asked).toEqual([LOST]);
    await mia.context().close();
});

const field = (key: string, more: Partial<FormField> = {}): FormField => ({
    key,
    label: key.toUpperCase(),
    type: 'text',
    required: false,
    max: 255,
    help: null,
    disabled: false,
    place: 'row',
    group: null,
    status: null,
    ...more,
});
const drawnWith = (fields: FormField[], values: Record<string, string>): Drawn => ({ fields, values });

test.describe('the form that both changes are in', () => {
    const [a, b] = [field('a'), field('b')];

    test('each field is taken from whoever changed it, and from her where both did', () => {
        const was = drawnWith([a, b, field('c'), field('d')], { a: '1', b: '1', c: '1', d: '1' });
        const now = drawnWith(was.fields, { a: '2', b: '1', c: '2', d: '2' });
        expect(merge(was, now, { a: '1', b: '3', c: '3', d: '2' }, [])).toEqual({
            values: { a: '2', b: '3', c: '3', d: '2' },
            mine: ['b', 'c', 'd'],
            both: ['c'],
            lost: [],
        });
    });

    test('a field that both had changed is asked about for as long as it differs', () => {
        const was = drawnWith([a, b], { a: '2', b: '1' });
        const now = drawnWith([a, b], { a: '2', b: '2' });
        expect(merge(was, now, { a: '3', b: '1' }, ['a']).both).toEqual(['a']);
        expect(merge(was, now, { a: '3', b: '1' }, []).both).toEqual([]);
        expect(merge(was, now, { a: '2', b: '1' }, ['a']).both).toEqual([]);
        expect(merge(was, drawnWith([a, b], { a: '3', b: '1' }), { a: '3', b: '1' }, ['a']).both).toEqual([]);
    });

    test('what the form can’t take is dropped, and named by its label', () => {
        const was = drawnWith([a, b, field('c'), field('d', { type: 'select', options: [['x', 'X'], ['y', 'Y']] })], { a: '1', b: '1', c: '1', d: 'x' });
        const now = drawnWith(
            [field('a', { disabled: true }), field('b', { type: 'number' }), field('d', { type: 'select', options: [['x', 'X']] }), field('e')],
            { a: '2', b: '5', d: 'x', e: 'new' },
        );
        expect(merge(was, now, { a: '9', b: '9', c: '9', d: 'y' }, [])).toEqual({
            values: { a: '2', b: '5', d: 'x', e: 'new' },
            mine: [],
            both: [],
            lost: ['C', 'A', 'B', 'D'],
        });
        // Whoever typed nothing there is told nothing of it.
        expect(merge(was, now, was.values, []).lost).toEqual([]);
    });

    test('a list of tick boxes keeps what can be ticked still, and is the same in any order', () => {
        const list = (...choices: string[]) => field('a', { type: 'checklist', options: choices.map((choice) => [choice, choice]) });
        const was = drawnWith([list('1', '2', '3')], { a: '1' });
        expect(merge(was, drawnWith([list('1', '3')], { a: '1' }), { a: '1,2,3' }, [])).toEqual({ values: { a: '1,3' }, mine: ['a'], both: [], lost: ['A'] });
        const both = drawnWith([list('1', '2', '3')], { a: '3,1' });
        expect(merge(was, both, { a: '1,3' }, [])).toEqual({ values: { a: '1,3' }, mine: ['a'], both: [], lost: [] });
        // One that went from the record with its choice is no loss of hers.
        expect(merge(was, drawnWith([list('2', '3')], { a: '' }), { a: '1,2' }, []).lost).toEqual([]);
    });

    test('the fields of one box at the side go together, and so does a field with the choice it shows for', () => {
        const side = { place: 'side', group: 'Publish' } as const;
        const publish = [field('a', side), field('b', side), field('c', { place: 'side', group: 'Other' })];
        const was = drawnWith(publish, { a: 'draft', b: '', c: '1' });
        const now = drawnWith(publish, { a: 'published', b: '', c: '2' });
        expect(merge(was, now, { a: 'draft', b: 'monday', c: '1' }, [])).toEqual({
            values: { a: 'draft', b: 'monday', c: '2' },
            mine: ['a', 'b'],
            both: ['a'],
            lost: [],
        });
        // One of the two can't be changed any more: a half would be nobody's.
        const closed = drawnWith([field('a', { ...side, disabled: true }), field('b', side)], { a: 'published', b: '' });
        expect(merge(was, closed, { a: 'draft', b: 'monday', c: '1' }, [])).toMatchObject({ values: { a: 'published', b: '' }, mine: [], lost: ['B'] });

        const tied = [a, field('b', { when: { all: [{ is: ['a', 'x'] }] } })];
        const chosen = merge(drawnWith(tied, { a: 'x', b: '1' }), drawnWith(tied, { a: 'y', b: '1' }), { a: 'x', b: '2' }, []);
        expect(chosen).toMatchObject({ values: { a: 'x', b: '2' }, both: ['a'] });
    });

    test('a package’s box is one thing, and one that came or went is no loss to whoever left it alone', () => {
        const box = (first: Record<string, string>, ...keys: string[]) => field('box-a', { type: 'box', fields: keys.map((key) => field(key)), first });
        const was = drawnWith([box({ words: 'w', file: '1' }, 'words', 'file')], { 'box-a': '' });
        const typed = { 'box-a': '{"words":"mine","file":"1"}' };
        const now = drawnWith([box({ words: 'w', file: '2' }, 'words', 'file')], { 'box-a': '' });
        const merged = merge(was, now, typed, []);
        expect(JSON.parse(merged.values['box-a']!)).toEqual({ words: 'mine', file: '1' });
        expect(merged.both).toEqual(['box-a']);
        // The other one did the same.
        const same = drawnWith([box({ words: 'mine', file: '1' }, 'words', 'file')], { 'box-a': '' });
        expect(merge(was, same, typed, [])).toMatchObject({ values: { 'box-a': '' }, both: [], lost: [] });
        // It is left alone, and shows what is stored.
        expect(merge(was, now, { 'box-a': '' }, [])).toEqual({ values: { 'box-a': '' }, mine: [], both: [], lost: [] });
        // It has another field by now, or lost one, or is gone.
        const more = drawnWith([box({ words: 'w', file: '1', more: 'm' }, 'words', 'file', 'more')], { 'box-a': '' });
        expect(JSON.parse(merge(was, more, typed, []).values['box-a']!)).toEqual({ words: 'mine', file: '1', more: 'm' });
        const less = drawnWith([box({ words: 'w' }, 'words')], { 'box-a': '' });
        expect(merge(was, less, typed, [])).toMatchObject({ values: { 'box-a': '' }, mine: [], lost: ['BOX-A'] });
        expect(merge(was, drawnWith([], {}), typed, [])).toEqual({ values: {}, mine: [], both: [], lost: ['BOX-A'] });
        expect(merge(drawnWith([], {}), was, {}, [])).toEqual({ values: { 'box-a': '' }, mine: [], both: [], lost: [] });
    });

    test('a password is nobody’s to keep', () => {
        const secret = field('a', { type: 'password' });
        const was = drawnWith([secret], { a: '' });
        expect(merge(was, was, { a: 'typed' }, [])).toEqual({ values: { a: '' }, mine: [], both: [], lost: [] });
    });
});
