import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { savedMeanwhile } from './meanwhile';
import { editorStands } from './still';

/** What the autosave and the compare screen do in a browser, on the door signs: a record that is no post. */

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

/** Every autosave the page sends, by its address and what it holds. */
function autosaves(page: Page) {
    const sent: { path: string; values: Record<string, string> }[] = [];
    page.on('request', (request) => {
        const { pathname } = new URL(request.url());
        if (pathname.endsWith('/autosave')) sent.push({ path: pathname, values: request.postDataJSON().values });
    });

    return sent;
}

/** The page draws what was typed a moment before, by a clock of its own that stands still here. */
async function minute(page: Page) {
    await page.clock.runFor(100);
    await page.clock.runFor(61_000);
}
const message = (page: Page) => page.locator('.autosave-message');
const SAVED = /^Draft saved at 1?\d:\d\d [ap]m\.$/;

/** Adds a sign and opens its form, with the page's clock in this test's hands. */
async function sign(page: Page, name: string, words = 'Knock first.') {
    await page.clock.install();
    await signIn(page);
    await page.goto('/admin/signs/new');
    await page.getByRole('textbox', { name: 'Room' }).fill(room(name));
    await page.getByLabel('Words').fill(words);
    await editorStands(page);
    await save(page, 'Add Sign');
    await page.goto('/admin/signs');
    await page.getByRole('link', { name: `Edit ${room(name)}`, exact: true }).click();
    await expect(page.getByRole('textbox', { name: 'Room' })).toHaveValue(room(name));
    await editorStands(page);

    return new URL(page.url()).pathname;
}

async function save(page: Page, button: string) {
    const answered = page.waitForResponse((response) => ['POST', 'PUT'].includes(response.request().method()));
    await page.getByRole('button', { name: button }).click();
    await (await answered).request().redirectedTo()?.response();
}

test('a form is kept once a minute while there are other words in it, and one nobody types in sends nothing', async ({ page }) => {
    const sent = autosaves(page);
    const address = await sign(page, 'Boiler room');
    await page.clock.runFor(300_000);
    expect(sent).toEqual([]);

    const words = page.getByLabel('Words');
    await words.fill('Knock twice.');
    await page.clock.runFor(30_000);
    await words.fill('Knock three times.');
    await page.clock.runFor(29_000);
    expect(sent).toEqual([]);
    await page.clock.runFor(2000);
    await expect(message(page)).toHaveText(SAVED);
    expect(sent).toEqual([
        { path: address.replace(/edit$/, 'autosave'), values: { room: room('Boiler room'), words: 'Knock three times.', notes: '' } },
    ]);

    // What was kept is not sent again, and what is no word is not kept.
    await page.getByLabel('Hangs').check();
    await page.clock.runFor(300_000);
    expect(sent).toHaveLength(1);

    // The words the record has already are kept nowhere.
    await words.fill('Knock first.');
    await minute(page);
    await expect.poll(() => sent.length).toBe(2);
    await expect(message(page)).toHaveText('');
    await page.reload();
    await expect(words).toHaveValue('Knock first.');
    await expect(page.getByText('There is an autosave')).toHaveCount(0);
});

test('a formatted text the editor would write otherwise is no change of the form’s', async ({ page }) => {
    const sent = autosaves(page);
    const address = await sign(page, 'Studio');
    // Written by something else: the editor has other ways with it, which are nobody's words.
    const notes = '<P>One<br>two &nbsp;three</P>\n\n<div><b>four</b></div><p></p>';
    await page.evaluate(
        ([path, notes]) => {
            const token = decodeURIComponent(/XSRF-TOKEN=([^;]+)/.exec(document.cookie)?.[1] ?? '');
            return fetch(path!, {
                method: 'PUT',
                redirect: 'manual',
                headers: { 'Content-Type': 'application/json', 'X-XSRF-TOKEN': token },
                body: JSON.stringify({ values: { room: 'Studio', words: 'Quiet.', notes } }),
            }).then(() => null);
        },
        [address, notes],
    );
    await page.reload();
    await expect(page.locator('iframe').contentFrame().getByText('four')).toBeVisible();
    await page.clock.runFor(200_000);
    expect(sent).toEqual([]);

    await page.getByLabel('Words').fill('Quiet, please.');
    await minute(page);
    await expect(message(page)).toHaveText(SAVED);
    expect(sent.map(({ values }) => values.notes)).toEqual([notes]);

    // What is typed into the editor is kept as what is typed anywhere else.
    await page.locator('iframe').contentFrame().getByText('four').click();
    await page.keyboard.type(' or five');
    // The editor says what was typed when it comes to it.
    await expect
        .poll(async () => {
            await page.clock.runFor(10_000);
            return sent.length;
        })
        .toBe(2);
    expect(sent[1]!.values.notes).toContain(' or five');
});

test('a form that is refused goes on being kept, and what was kept stands beside what somebody else saved', async ({ page, browser, baseURL }) => {
    const sent = autosaves(page);
    await sign(page, 'Loft');
    const context = await browser.newContext({ baseURL });
    const other = await context.newPage();
    await signIn(other);
    await other.goto(page.url());
    await other.getByLabel('Words').fill('Theirs.');
    const saves = await savedMeanwhile(page, page.url(), async () => {
        await save(other, 'Update Sign');
        await expect(other.getByRole('status')).toHaveText('Sign updated.');
    });
    const [name, words] = [page.getByRole('textbox', { name: 'Room' }), page.getByLabel('Words')];
    await name.fill('');
    await words.fill('Mine.');
    await page.getByRole('button', { name: 'Update Sign' }).click();
    await expect(page.locator('#field-room-error')).toBeVisible();
    await expect(words).toHaveValue('Mine.');
    await words.fill('Mine, longer.');
    await minute(page);
    await expect(message(page)).toHaveText(SAVED);
    expect(sent.at(-1)!.values.words).toBe('Mine, longer.');

    // Once it is sent as it should be, it isn't saved over theirs, and what was typed is still there and beside it.
    await name.fill(room('Loft'));
    await page.getByRole('button', { name: 'Update Sign' }).click();
    const refusal = page.getByRole('alert').filter({ hasText: 'Somebody else saved this sign after you opened it' });
    await expect(refusal.getByRole('link', { name: 'Compare the two' })).toBeVisible();
    await expect(words).toHaveValue('Mine, longer.');
    await expect(page.getByText('There is an autosave')).toHaveCount(0);
    expect(saves()).toBe(2);
    await context.close();
});

test('a form that was left says that there is an autosave, which can be compared and restored', async ({ page }) => {
    const address = await sign(page, 'Attic', 'Mind your head.\nNo naked flames.');
    await page.getByLabel('Words').fill('Mind your <b>feet</b>.\nNo naked flames.');
    await minute(page);
    await expect(message(page)).toHaveText(SAVED);

    await page.goto(address);
    await expect(page.getByLabel('Words')).toHaveValue('Mind your head.\nNo naked flames.');
    const notice = page.locator('.notice-warning');
    await expect(notice).toHaveText('There is an autosave of this sign that is more recent than the version below. View the autosave');
    await notice.getByRole('link', { name: 'View the autosave' }).click();

    await expect(page.getByRole('heading', { name: `Compare Revisions of “${room('Attic')}”`, level: 1 })).toBeVisible();
    await expect(page.locator('.compare-meta', { hasText: 'Autosave by' })).toBeVisible();
    await expect(page.locator('.compare-diff del')).toHaveText(['head']);
    // What was typed is text here, also where it reads like HTML.
    await expect(page.locator('.compare-diff td.is-new')).toHaveText('Added: Mind your <b>feet</b>.');
    await expect(page.locator('.compare-diff b')).toHaveCount(0);
    await page.getByRole('button', { name: 'Restore This Autosave' }).click();

    await expect(page).toHaveURL(new RegExp(`${address}$`));
    await expect(page.locator('.notice-success')).toContainText('Sign restored to autosave from ');
    await expect(page.getByLabel('Words')).toHaveValue('Mind your <b>feet</b>.\nNo naked flames.');
    await expect(page.locator('.notice-warning')).toHaveCount(0);
    await expect(page.getByText('Revisions: 1 Browse')).toBeVisible();
});

test('a save lets go of what was kept, and leaves the version before it', async ({ page }) => {
    const address = await sign(page, 'Cellar', 'One.');
    for (const words of ['Two.', 'Three.']) {
        await page.getByLabel('Words').fill(words);
        await minute(page);
        await expect(message(page)).toHaveText(SAVED);
        await save(page, 'Update Sign');
        await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
        await expect(message(page)).toHaveText('');
    }
    await page.goto(address);
    await expect(page.locator('.notice-warning')).toHaveCount(0);
    await editorStands(page);
    await page.getByRole('link', { name: 'Browse revisions' }).click();

    // It opens at the sign as it is, beside the version before.
    const diff = page.locator('.compare-diff');
    await expect(diff.locator('td.is-gone')).toHaveText('Deleted: Two.');
    await expect(diff.locator('td.is-new')).toHaveText('Added: Three.');
    await expect(page.getByRole('button', { name: 'Restore This Revision' })).toBeDisabled();
    await expect(page.getByRole('button', { name: 'Next' })).toBeDisabled();
    await page.getByRole('button', { name: 'Previous' }).click();
    await expect(diff.locator('td.is-gone')).toHaveText('Deleted: One.');
    await expect(diff.locator('td.is-new')).toHaveText('Added: Two.');

    // Any two, and the slider by its keys.
    await page.getByLabel('Compare any two revisions').check();
    await page.getByRole('slider', { name: 'Compare to' }).focus();
    await page.keyboard.press('ArrowRight');
    await page.clock.runFor(200);
    await expect(diff.locator('td.is-gone')).toHaveText('Deleted: One.');
    await expect(diff.locator('td.is-new')).toHaveText('Added: Three.');
    await page.getByLabel('Compare any two revisions').uncheck();
    await page.getByRole('slider', { name: 'Select a revision' }).focus();
    await page.keyboard.press('ArrowLeft');
    await page.clock.runFor(200);
    await expect(diff.locator('td.is-new')).toHaveText('Added: Two.');
    await page.getByRole('button', { name: 'Restore This Revision' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign restored to revision from ');
    await expect(page.getByLabel('Words')).toHaveValue('Two.');
    await expect(page.getByText('Revisions: 3 Browse')).toBeVisible();
});

test('what was found by searching keeps its name while the form holds it', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await page.goto('/admin/signs/new');
    await editorStands(page);
    const keeper = page.locator('#field-keeper');
    const hangs = page.getByLabel('Hangs');
    await expect(keeper).toHaveCount(0);
    await hangs.check();
    // None of the hundred that the form came with.
    await expect(keeper.locator('option', { hasText: 'Grace Hopper' })).toHaveCount(0);
    const search = page.getByRole('searchbox', { name: 'Search Looks after it' });
    await search.fill('grace hop');
    await search.press('Enter');
    await expect(page.locator('.admin-lookup-said')).toHaveText('1 found.');
    await keeper.selectOption({ label: 'Grace Hopper' });
    const chosen = keeper.locator('option:checked');

    // Somebody changes their mind about "Hangs", and changes it back.
    await hangs.uncheck();
    await expect(keeper).toHaveCount(0);
    await hangs.check();
    await expect(chosen).toHaveText('Grace Hopper');

    // The form comes back with what is wrong with it.
    await save(page, 'Add Sign');
    await expect(page.locator('#field-room-error')).toBeVisible();
    await expect(chosen).toHaveText('Grace Hopper');

    // It becomes that of a draft.
    await page.getByLabel('Words').fill('Mind the step.');
    const drafted = page.waitForResponse((response) => response.url().endsWith('/admin/signs/autosave'));
    await minute(page);
    await drafted;
    await expect(page).toHaveURL(/\/admin\/signs\/\d+\/edit$/);
    await expect(chosen).toHaveText('Grace Hopper');
    await hangs.uncheck();
    await hangs.check();
    await expect(chosen).toHaveText('Grace Hopper');
    await page.getByRole('textbox', { name: 'Room' }).fill(room('Stairs'));
    await save(page, 'Update Sign');
    await expect(page.locator('.notice-success')).toContainText('Sign updated.');
    await expect(chosen).toHaveText('Grace Hopper');

    // Words that were kept and are restored leave who it is.
    await page.getByLabel('Words').fill('Mind both steps.');
    await minute(page);
    await expect(message(page)).toHaveText(SAVED);
    await page.goto(page.url());
    await page.getByRole('link', { name: 'View the autosave' }).click();
    await page.getByRole('button', { name: 'Restore This Autosave' }).click();
    await expect(page.locator('.notice-success')).toContainText('Sign restored to autosave from ');
    await expect(page.getByLabel('Words')).toHaveValue('Mind both steps.');
    await expect(chosen).toHaveText('Grace Hopper');
});

test('a new record becomes a draft with the first autosave, and the form goes on with it', async ({ page }) => {
    const sent = autosaves(page);
    await page.clock.install();
    await signIn(page);
    await page.goto('/admin/signs/new');
    await editorStands(page);
    const words = page.getByLabel('Words');
    await words.fill('   \n ');
    await minute(page);
    expect(sent).toEqual([]);

    await words.fill('Closed on');
    await words.focus();
    const drafted = page.waitForResponse((response) => response.url().endsWith('/admin/signs/autosave'));
    await minute(page);
    await drafted;
    await page.keyboard.press('End');
    await page.keyboard.type(' Mondays');
    await expect(page).toHaveURL(/\/admin\/signs\/\d+\/edit$/);
    await expect(message(page)).toHaveText(SAVED);
    // The field somebody types in is the same one, and holds all of it.
    await expect(words).toHaveValue('Closed on Mondays');
    await expect(words).toBeFocused();
    await expect(page.getByRole('heading', { name: 'Edit Sign', level: 1 })).toBeVisible();
    await page.keyboard.type(' and Tuesdays');
    await minute(page);
    await expect.poll(() => sent.length).toBe(2);
    expect(sent[1]!.path).toMatch(/\/admin\/signs\/\d+\/autosave$/);
    await expect(message(page)).toHaveText(SAVED);

    await page.getByRole('textbox', { name: 'Room' }).fill(room('Reading room'));
    await save(page, 'Update Sign');
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
    await page.goto('/admin/signs');
    await expect(page.getByRole('link', { name: `Edit ${room('Reading room')}`, exact: true })).toHaveCount(1);
    await expect(page.getByRole('row', { name: new RegExp(room('Reading room')) })).toContainText('—');
});

test('a save that is pressed while a new form is being kept saves that draft and makes no second record', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await page.goto('/admin/signs');
    const before = await page.locator('tbody tr').count();
    await page.goto('/admin/signs/new');
    await editorStands(page);
    await page.getByRole('textbox', { name: 'Room' }).fill('Loft');
    await page.getByLabel('Words').fill('Ladder.');
    let let_go = () => {};
    const waits = new Promise<void>((done) => (let_go = done));
    await page.route('**/admin/signs/autosave', async (route) => {
        await waits;
        await route.continue();
    });
    const asked = page.waitForRequest('**/admin/signs/autosave');
    await minute(page);
    await asked;
    await page.getByRole('button', { name: 'Add Sign' }).click();
    await expect(page.getByRole('button', { name: 'Add Sign' })).toBeDisabled();
    let_go();
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
    await page.goto('/admin/signs');
    await expect(page.locator('tbody tr')).toHaveCount(before + 1);
});

test('nothing is kept while the form itself is being saved, however long that takes', async ({ page }) => {
    const address = await sign(page, 'Pantry');
    const sent = autosaves(page);
    await page.getByLabel('Words').fill('Shut the door.');
    let let_go = () => {};
    const waits = new Promise<void>((done) => (let_go = done));
    await page.route(`**${address}`, async (route) => {
        if (route.request().method() === 'PUT') await waits;
        await route.continue();
    });
    // Drawn, and its minute begun.
    await page.clock.runFor(100);
    await page.getByRole('button', { name: 'Update' }).click();
    await expect(page.getByRole('button', { name: 'Update' })).toBeDisabled();
    await minute(page);
    await minute(page);
    let_go();
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
    expect(sent).toEqual([]);
    // It goes on afterwards.
    await page.getByLabel('Words').fill('Shut it quietly.');
    await minute(page);
    await expect(message(page)).toHaveText(SAVED);
    expect(sent.map((one) => one.values.words)).toEqual(['Shut it quietly.']);
});

test('what could not be kept is said in a line, nothing typed is lost, and it is tried again', async ({ page, context }) => {
    const address = await sign(page, 'Garage');
    const words = page.getByLabel('Words');
    const answers: (number | 'abort')[] = ['abort', 500, 404];
    const said = [
        'What you typed could not be kept just now. It is tried again in a minute.',
        'What you typed could not be kept just now. It is tried again in a minute.',
        'This is not there any more, so what you type is not being kept. Copy it before you leave this page.',
    ];
    let answer: number | 'abort' = 'abort';
    await page.route('**/autosave', (route) =>
        answer === 'abort' ? route.abort() : route.fulfill({ status: answer, body: 'no' }),
    );
    for (const [index, next] of answers.entries()) {
        answer = next;
        await words.fill(`Try ${index}`);
        await minute(page);
        await expect(message(page)).toHaveText(said[index]!);
        await expect(words).toHaveValue(`Try ${index}`);
    }
    await page.unroute('**/autosave');
    await minute(page);
    await expect(message(page)).toHaveText(SAVED);

    // Signed out in another tab: also with a text that is longer than a guest may send.
    const cookies = await context.cookies();
    await context.clearCookies();
    for (const text of ['Short', 'long '.repeat(40_000)]) {
        await words.fill(text);
        const answered = page.waitForResponse((response) => response.url().endsWith('/autosave'));
        await minute(page);
        await answered;
        await expect(message(page)).toHaveText(
            'You are signed out, so what you type is not being kept. Sign in again in another tab, and go on here.',
        );
    }
    await context.addCookies(cookies);
    await minute(page);
    await expect(message(page)).toHaveText(SAVED);
    await page.goto(address);
    await expect(page.locator('.notice-warning')).toContainText('There is an autosave of this sign');
});

test('two windows of one person: an autosave makes neither window’s save fail, and a save ends its own', async ({ page, context }) => {
    const address = await sign(page, 'Porch', 'Ring.');
    const other = await context.newPage();
    await other.clock.install();
    await other.goto(address);
    await editorStands(other);
    await other.getByLabel('Words').fill('Ring the bell.');
    await minute(other);
    await expect(message(other)).toHaveText(SAVED);

    // The first window saves: what the second one kept is not what it saved.
    await page.getByRole('textbox', { name: 'Room' }).fill('Front porch');
    await save(page, 'Update Sign');
    await expect(page.locator('.notice-success')).toHaveText('Sign updated.');
    // The second one kept on: its save is told that the record changed, and its words are still there.
    await save(other, 'Update Sign');
    await expect(other.locator('.notice-error')).toBeVisible();
    await page.goto(`${address.replace(/edit$/, 'revisions')}?revision=autosave`);
    await expect(page.locator('.compare-meta', { hasText: 'Autosave by' })).toBeVisible();
});
