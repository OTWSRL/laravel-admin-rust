import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { LAST_GENRES } from './genres';

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** A name no earlier run of these tests left behind: the genres are kept while the server runs. */
const run = Date.now().toString(36);

/** The box of genres on the form that adds a bookmark, with the title typed and nothing of it saved. */
async function open(page: Page, title: string) {
    await signIn(page);
    await page.goto('/admin/bookmarks/new');
    await page.getByPlaceholder('Add title').fill(title);

    return box(page);
}

function box(page: Page) {
    const all = page.locator('.postbox', { has: page.getByRole('heading', { name: 'Genres', exact: true }) });

    return {
        all,
        tree: all.getByRole('group', { name: 'Genres' }),
        link: all.getByRole('button', { name: '+ Add Genre' }),
        name: all.getByRole('textbox', { name: 'New Genre Name' }),
        parent: all.getByRole('combobox', { name: 'Parent Genre' }),
        add: all.getByRole('button', { name: 'Add Genre', exact: true }),
        wrong: all.getByRole('alert'),
        choice: (name: string) => all.getByRole('checkbox', { name, exact: true }),
    };
}

/** What the box sends to add a genre, as it is sent. */
function sent(page: Page): string[] {
    const all: string[] = [];
    page.on('request', (request) => {
        if (request.method() === 'POST' && request.url().endsWith('/admin/genres')) all.push(request.postData() ?? '');
    });

    return all;
}

/** Saves the form, and gives what the save sent for its fields once its answer and the page it leads to are in. */
async function save(page: Page, button: string): Promise<Record<string, string>> {
    const answered = page.waitForResponse((response) => ['POST', 'PUT'].includes(response.request().method()));
    await page.getByRole('button', { name: button }).click();
    const answer = await answered;
    await answer.request().redirectedTo()?.response();

    return answer.request().postDataJSON().values;
}

test('a genre is added where it is wanted, ticked under its parent, and the rest of the form is as it was', async ({ page }) => {
    const failed: string[] = [];
    page.on('pageerror', (error) => failed.push(error.message));
    const title = `Added ${run}`;
    const genres = await open(page, title);
    const all = sent(page);
    await page.getByRole('group', { name: 'Topics' }).getByLabel('Space').check();
    await page.getByRole('combobox', { name: 'Tags' }).fill('unsaved');

    // The link opens the box, with the name field ready, and closes it.
    await expect(genres.link).toHaveAttribute('aria-expanded', 'false');
    await expect(genres.name).toBeHidden();
    await genres.link.click();
    await expect(genres.link).toHaveAttribute('aria-expanded', 'true');
    await expect(genres.name).toBeFocused();
    // The parents are the tree's own choices, each under its own.
    await expect(genres.parent.getByRole('option').first()).toHaveText('— Parent Genre —');
    expect(await genres.parent.getByRole('option', { name: 'Crime' }).evaluate((one) => one.textContent)).toBe(
        '\u00a0\u00a0\u00a0Crime',
    );

    const [top, under] = [`<b>Poems</b> ${run}`, `Odes ${run}`];
    await genres.name.fill(top);
    await genres.add.click();
    await expect(genres.choice(top)).toBeChecked();
    await expect(genres.tree.locator(':scope > li').first()).toHaveText(top);
    await expect(genres.name).toHaveValue('');
    await expect(genres.name).toBeFocused();
    await expect(genres.all.locator('[aria-live]')).toHaveText(`Genre added: ${top}.`);

    // The new one can be a parent at once, and what stands under it stands under it in the tree.
    await genres.name.fill(under);
    await genres.parent.selectOption({ label: top });
    await genres.add.click();
    await expect(genres.choice(under)).toBeChecked();
    await expect(genres.tree.locator(':scope > li', { hasText: top }).locator('ul.children label')).toHaveText(under);
    await expect(genres.parent).toHaveValue('');

    // One at the last level that a genre may stand at is no parent for another.
    await genres.name.fill(`Lowest ${run}`);
    await genres.parent.selectOption({ label: `\u00a0\u00a0\u00a0${under}` });
    await genres.add.click();
    await expect(genres.choice(`Lowest ${run}`)).toBeChecked();
    await expect(genres.parent.getByRole('option', { name: under })).toHaveCount(1);
    await expect(genres.parent.getByRole('option', { name: `Lowest ${run}` })).toHaveCount(0);
    expect(all).toHaveLength(3);

    // Nothing else of the form was sent, saved or lost.
    await expect(page).toHaveURL('/admin/bookmarks/new');
    await expect(page.getByPlaceholder('Add title')).toHaveValue(title);
    await expect(page.getByRole('combobox', { name: 'Tags' })).toHaveValue('unsaved');
    const values = await save(page, 'Add Bookmark');
    expect([values.topics, values.tags]).toEqual(['6', 'unsaved']);
    expect(values.genres?.split(',')).toHaveLength(3);
    // Nor does the page after say anything of the genres.
    await expect(page.getByText('Bookmark added.')).toBeVisible();
    await expect(page.getByText('Genre added.')).toHaveCount(0);

    await page.getByRole('link', { name: title }).click();
    await expect(genres.choice(top)).toBeChecked();
    await expect(genres.tree.locator('ul.children label', { hasText: under })).toBeVisible();
    expect(failed).toEqual([]);
});

test('Enter in the name adds the genre and saves nothing, and two clicks at once add one', async ({ page, browserName }) => {
    const genres = await open(page, `Keys ${run}`);
    const all = sent(page);
    // By the keys alone: the link is where Tab comes to after the tree, and Space presses it.
    await genres.tree.getByRole('checkbox').last().focus();
    // Safari's Tab passes over buttons, unless the person set it otherwise.
    if (browserName === 'webkit') await genres.link.focus();
    else await page.keyboard.press('Tab');
    await expect(genres.link).toBeFocused();
    await page.keyboard.press('Space');
    await page.keyboard.type(`Keyed ${run}`);
    await page.keyboard.press('Enter');
    await expect(genres.choice(`Keyed ${run}`)).toBeChecked();
    await expect(page).toHaveURL('/admin/bookmarks/new');
    expect(all).toHaveLength(1);

    // The answer takes its time, and the button is pressed again meanwhile, and Enter too.
    await page.route('**/admin/genres', async (route) => {
        await new Promise((resolve) => setTimeout(resolve, 400));
        await route.continue();
    });
    await genres.name.fill(`Twice ${run}`);
    await genres.add.dblclick();
    await genres.name.press('Enter');
    await expect(genres.choice(`Twice ${run}`)).toBeChecked();
    expect(all).toHaveLength(2);
    await expect(genres.wrong).toHaveCount(0);

    // Someone who went on writing while it was on its way is left where they write.
    await genres.name.fill(`Meanwhile ${run}`);
    await genres.add.click();
    await page.getByPlaceholder('Add title').click();
    await expect(genres.choice(`Meanwhile ${run}`)).toBeChecked();
    await expect(page.getByPlaceholder('Add title')).toBeFocused();
});

test('what is refused is said at the field it is about, and what was typed stays', async ({ page }) => {
    const genres = await open(page, `Refused ${run}`);
    await genres.link.click();
    await genres.add.click();
    await expect(genres.wrong).toHaveText('Name is required.');
    await expect(genres.name).toHaveAttribute('aria-invalid', 'true');
    await expect(genres.name).toHaveAccessibleDescription('Name is required.');
    await expect(genres.name).toBeFocused();
    await genres.name.fill('Crime');
    await genres.name.press('Enter');
    await expect(genres.wrong).toHaveText('There is a genre with that name already.');
    await expect(genres.name).toHaveValue('Crime');

    // A parent someone else deleted meanwhile.
    const doomed = `Doomed ${run}`;
    await genres.name.fill(doomed);
    await genres.add.click();
    await expect(genres.choice(doomed)).toBeChecked();
    const other = await page.context().newPage();
    other.on('dialog', (dialog) => dialog.accept());
    await other.goto(LAST_GENRES);
    const row = other.locator('.wp-list-table tbody tr', { hasText: doomed });
    await row.hover();
    await row.getByRole('button', { name: 'Delete' }).click();
    await expect(other.getByText('The genres were deleted.')).toBeVisible();
    await other.close();
    await genres.name.fill(`Orphan ${run}`);
    await genres.parent.selectOption({ label: doomed });
    await genres.add.click();
    await expect(genres.wrong).toHaveText('Choose one of the options for Parent Genre.');
    await expect(genres.parent).toHaveAttribute('aria-invalid', 'true');
    await expect(genres.name).not.toHaveAttribute('aria-invalid', 'true');
    await expect(genres.parent).toBeFocused();
    // Put right, it is added, and the refusal is gone with what it was about.
    await genres.parent.selectOption({ label: '— Parent Genre —' });
    await genres.add.click();
    await expect(genres.choice(`Orphan ${run}`)).toBeChecked();
    await expect(genres.wrong).toHaveCount(0);
    await expect(genres.parent).not.toHaveAttribute('aria-invalid', 'true');
});

test('a session that ended is said, and what the box says to do then works', async ({ page }) => {
    const title = `Ended ${run}`;
    const genres = await open(page, title);
    const all = sent(page);
    await page.context().clearCookies();
    await genres.link.click();
    await genres.name.fill(`Later ${run}`);
    // A browser that doesn't say where a request comes from, as none does on a site without https, is found out by the
    // token of the session that has ended.
    await page.route('**/admin/genres', async (route) => {
        const headers = Object.entries(route.request().headers()).filter(([name]) => !name.startsWith('sec-fetch'));
        const response = await route.fetch({ headers: Object.fromEntries(headers) });
        expect(response.headers()['x-csrf-error']).toBe('token-mismatch');
        await route.fulfill({ response });
    });
    const said = 'You are signed out, so nothing was added. Sign in again in another tab, then add it here.';
    await genres.add.click();
    await expect(genres.wrong).toHaveText(said);
    await expect(genres.name).toHaveValue(`Later ${run}`);
    await page.unroute('**/admin/genres');
    // Any other browser is told by the admin's own door.
    const answer = page.waitForResponse('**/admin/genres');
    await genres.add.click();
    expect((await answer).status()).toBe(401);
    await expect(genres.wrong).toHaveText(said);

    const other = await page.context().newPage();
    await signIn(other);
    await other.close();
    await genres.add.click();
    await expect(genres.choice(`Later ${run}`)).toBeChecked();
    expect(all).toHaveLength(3);
    // The form itself goes with the new session too.
    await save(page, 'Add Bookmark');
    await expect(page.getByRole('link', { name: title })).toBeVisible();

    // What says that a request comes from the site's own pages is asked here as of every form: with the person's
    // cookies and without it, nothing is added.
    const forged = await page.request.post('/admin/genres', {
        headers: { Accept: 'application/json' },
        data: { values: { name: `Forged ${run}` } },
    });
    expect([forged.status(), forged.headers()['x-csrf-error']]).toEqual([403, 'token-mismatch']);
    // It would stand after the one that was added last.
    await page.goto(LAST_GENRES);
    await expect(page.getByRole('link', { name: `Edit Later ${run}`, exact: true })).toBeVisible();
    await expect(page.getByRole('link', { name: `Forged ${run}` })).toHaveCount(0);
});

test('an answer that is lost is not taken for either, and what the box says to do then shows which', async ({ page }) => {
    const title = `Lost ${run}`;
    const genres = await open(page, title);
    // The server adds it, and its answer never comes.
    await page.route('**/admin/genres', async (route) => {
        await route.fetch();
        await route.abort();
    });
    await genres.link.click();
    await genres.name.fill(`Unheard ${run}`);
    await genres.add.click();
    await expect(genres.wrong).toHaveText(
        "It can't be told whether that was added. Save this form, open it again, and look for it in this list before you add it again.",
    );
    await expect(genres.choice(`Unheard ${run}`)).toHaveCount(0);
    await save(page, 'Add Bookmark');
    await page.getByRole('link', { name: title }).click();
    await expect(genres.choice(`Unheard ${run}`)).toBeVisible();
    await expect(genres.choice(`Unheard ${run}`)).not.toBeChecked();

    // Rights that were taken away while the form was open.
    await page.unroute('**/admin/genres');
    await page.route('**/admin/genres', (route) => route.fulfill({ status: 403, body: 'Forbidden' }));
    await genres.link.click();
    await genres.name.fill(`Barred ${run}`);
    await genres.add.click();
    await expect(genres.wrong).toHaveText('Sorry, you are not allowed to add this.');
});

test('a form that is refused keeps the genre that was added while it was filled in', async ({ page }) => {
    const genres = await open(page, '');
    await genres.link.click();
    await genres.name.fill(`Kept ${run}`);
    await genres.add.click();
    await expect(genres.choice(`Kept ${run}`)).toBeChecked();
    await page.getByRole('combobox', { name: 'Tags' }).fill('a name of more than twenty characters');
    const refused = await save(page, 'Add Bookmark');
    await expect(page.locator('#field-tags-error')).toBeVisible();
    await expect(genres.choice(`Kept ${run}`)).toBeChecked();
    await page.getByPlaceholder('Add title').fill(`Refused first ${run}`);
    await page.getByRole('button', { name: /^Remove term/ }).click();
    const values = await save(page, 'Add Bookmark');
    expect(values.genres).toBe(refused.genres);
    await expect(page.getByRole('link', { name: `Refused first ${run}` })).toBeVisible();
});

test('on a phone the box for a new genre is as wide as the tree, and nothing is wider than the screen', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const genres = await open(page, `Phone ${run}`);
    await genres.link.click();
    const [tree, name, parent] = [await genres.tree.boundingBox(), await genres.name.boundingBox(), await genres.parent.boundingBox()];
    for (const one of [name, parent]) expect(Math.abs(one!.width - tree!.width)).toBeLessThanOrEqual(2);
    const longest = run.padEnd(30, 'x');
    await genres.name.fill(longest);
    await genres.parent.selectOption({ index: 1 });
    await genres.add.click();
    await expect(genres.choice(longest)).toBeChecked();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});

test('an action is left off the one record it is never run on, on the list and on its own screen', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/genres');
    const row = (name: string) => page.locator('.wp-list-table tbody tr', { has: page.getByRole('link', { name: `Edit ${name}`, exact: true }) });
    for (const [name, deletes] of [['Fiction', 1], ['Unsorted', 0]] as const) {
        await row(name).hover();
        await expect(row(name).locator('.row-actions').getByRole('link').first()).toBeVisible();
        await expect(row(name).getByRole('button', { name: 'Delete' })).toHaveCount(deletes);
        // Nothing else is done with what is ticked here.
        await expect(row(name).getByRole('checkbox')).toHaveCount(deletes);
    }
    await row('Unsorted').getByRole('link', { name: 'Edit Unsorted', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Edit Genre', level: 1 })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Delete' })).toHaveCount(0);
    await page.goto('/admin/genres/2/edit');
    await expect(page.getByRole('button', { name: 'Delete' })).toHaveCount(1);
});
