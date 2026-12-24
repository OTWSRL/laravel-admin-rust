import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Saves the form, and gives what the save sent for its fields once its answer and the page it leads to are in. */
async function save(page: Page, button: string): Promise<Record<string, string>> {
    const answered = page.waitForResponse((response) => ['POST', 'PUT'].includes(response.request().method()));
    await page.getByRole('button', { name: button }).click();
    const answer = await answered;
    await answer.request().redirectedTo()?.response();

    return answer.request().postDataJSON().values;
}

/** The names a box of tags holds, in its order. */
const held = (page: Page) => page.locator('#field-tags').locator('xpath=../..').locator('.tagchecklist li > span');

/** Every file of the admin's a page fetched, by name. */
function fetched(page: Page): string[] {
    const files: string[] = [];
    page.on('request', (request) => {
        const name = /\/(\w+\.js)(\?|$)/.exec(request.url())?.[1];
        if (name) files.push(name);
    });

    return files;
}

/** A title no earlier run of these tests left behind: the bookmarks are kept while the server runs. */
const run = Date.now().toString(36);

test('the file that draws the two fields is fetched by a form that has one, and by no other page', async ({ page }) => {
    const files = fetched(page);
    await signIn(page);
    for (const path of ['/admin/bookmarks', '/admin/notes/new', '/admin/tasks/new']) await page.goto(path);
    expect(files).not.toContain('fields.js');
    await page.goto('/admin/bookmarks/new');
    await expect(page.getByRole('group', { name: 'Topics' })).toBeVisible();
    expect(files.filter((name) => name === 'fields.js')).toHaveLength(1);
});

test('the boxes stand at the side, a tree and a line to type in, and what is ticked comes first', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/bookmarks');
    await page.getByRole('link', { name: 'Orbits' }).first().click();
    await expect(page.getByRole('heading', { name: 'Edit Bookmark', level: 1 })).toBeVisible();

    const topics = page.getByRole('group', { name: 'Topics' });
    // Ticked and first, with nothing above them that is ticked too; the rest below, each under the one it belongs
    // to. A label that holds HTML is text.
    await expect(topics.getByRole('checkbox')).toHaveCount(6);
    await expect(topics.locator('label')).toHaveText(['World', 'Space', 'News', 'Local', 'Village <b>hall</b>', 'Science']);
    await expect(topics.getByRole('checkbox', { checked: true })).toHaveCount(2);
    await expect(topics.locator('ul.children ul.children label')).toHaveText('Village <b>hall</b>');
    await expect(held(page)).toHaveText(['rust', '<i>physics</i>']);
    await expect(page.locator('#field-tags').locator('xpath=ancestor::*[contains(@class,"tagsdiv")]//i')).toHaveCount(0);

    // Each box is named once: the heading above it is its name.
    for (const name of ['Topics', 'Tags']) {
        await expect(page.locator('.postbox').getByRole('heading', { name, exact: true })).toBeVisible();
        await expect(page.locator('.postbox label', { hasText: `${name}:` })).toHaveClass('screen-reader-text');
    }
    // A field that isn't its box's namesake keeps its label.
    await expect(page.locator('.postbox label', { hasText: 'Address' })).not.toHaveClass('screen-reader-text');
});

test('what is ticked comes first as a tree of its own, each under the nearest above it that is ticked too', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/bookmarks/new');
    const title = `Nested ${run}`;
    await page.getByPlaceholder('Add title').fill(title);
    const topics = page.getByRole('group', { name: 'Topics' });
    for (const name of ['News', 'Village <b>hall</b>', 'Space']) await topics.getByLabel(name, { exact: true }).check();
    await save(page, 'Add Bookmark');
    await page.getByRole('link', { name: title }).click();
    await expect(page.getByRole('heading', { name: 'Edit Bookmark', level: 1 })).toBeVisible();

    await expect(topics.locator('label')).toHaveText(['News', 'Village <b>hall</b>', 'Space', 'Local', 'World', 'Science']);
    await expect(topics.locator(':scope > li > label')).toHaveText(['News', 'Space', 'Local', 'World', 'Science']);
    await expect(topics.locator('ul.children')).toHaveCount(1);
    await expect(topics.getByRole('checkbox', { checked: true })).toHaveCount(3);
});

test('what is ticked and typed is what is sent, the name still being typed too', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/bookmarks/new');
    const title = `Sent ${run}`;
    await page.getByPlaceholder('Add title').fill(title);
    const topics = page.getByRole('group', { name: 'Topics' });
    await topics.getByLabel('Space').check();
    await topics.getByLabel('Local').check();
    await topics.getByLabel('Science').check();
    await topics.getByLabel('Science').uncheck();

    const box = page.getByRole('combobox', { name: 'Tags' });
    await box.pressSequentially('one, two');
    await expect(held(page)).toHaveText(['one']);
    // Enter adds the tag and saves nothing.
    await box.press('Enter');
    await expect(held(page)).toHaveText(['one', 'two']);
    await expect(page).toHaveURL('/admin/bookmarks/new');
    await box.fill('three');
    await page.getByRole('button', { name: 'Add', exact: true }).click();
    // Said twice, it is there once.
    await box.pressSequentially('one,');
    await expect(held(page)).toHaveText(['one', 'two', 'three']);
    await page.getByRole('button', { name: 'Remove term: two' }).click();
    await expect(held(page)).toHaveText(['one', 'three']);
    await expect(box).toBeFocused();
    await box.pressSequentially('last');

    const sent = await save(page, 'Add Bookmark');
    expect([sent.topics, sent.tags]).toEqual(['2,6', 'one, three, last']);
    const row = page.getByRole('row', { name: title });
    await expect(row).toContainText('Local, Space');
    await expect(row).toContainText('one, three, last');
});

test('names are suggested while one is typed, and chosen with the keys or the pointer', async ({ page }) => {
    await signIn(page);
    const asked: string[] = [];
    page.on('request', (request) => {
        const url = new URL(request.url());
        if (url.pathname.endsWith('/bookmarks/names')) asked.push(url.search);
    });
    await page.goto('/admin/bookmarks/new');
    const box = page.getByRole('combobox', { name: 'Tags' });
    const found = page.getByRole('listbox', { name: 'Tags' });

    // One letter asks nothing. Letters typed in one go ask once.
    await box.pressSequentially('r');
    await page.waitForTimeout(400);
    expect(asked).toEqual([]);
    await box.pressSequentially('ust');
    await expect(found.getByRole('option')).toHaveText(['rust', 'rustaceans']);
    expect(asked).toEqual(['?lookup=tags&s=rust']);
    await expect(box).toHaveAttribute('aria-expanded', 'true');

    await box.press('ArrowDown');
    await box.press('ArrowDown');
    await expect(found.getByRole('option', { selected: true })).toHaveText('rustaceans');
    await box.press('Enter');
    await expect(held(page)).toHaveText(['rustaceans']);
    await expect(box).toHaveValue('');
    await expect(found).toBeHidden();

    // A name that is HTML is shown and added as the text it is.
    await box.pressSequentially('phys');
    await found.getByRole('option', { name: '<i>physics</i>' }).click();
    await expect(held(page)).toHaveText(['rustaceans', '<i>physics</i>']);

    // Escape puts the suggestions away and leaves what was typed.
    await box.pressSequentially('rust');
    await expect(found).toBeVisible();
    await box.press('Escape');
    await expect(found).toBeHidden();
    await expect(box).toHaveValue('rust');
});

test('the names used most are offered on request, the most used the largest', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/bookmarks/new');
    const link = page.getByRole('button', { name: 'Choose from the most used tags' });
    await expect(link).toHaveAttribute('aria-expanded', 'false');
    await link.click();
    const cloud = page.locator('.the-tagcloud');
    const size = (name: string) =>
        cloud.getByRole('button', { name, exact: true }).evaluate((one) => Number.parseFloat(getComputedStyle(one).fontSize));
    expect(await size('rust')).toBeGreaterThan(await size('rustaceans'));
    await cloud.getByRole('button', { name: 'rust', exact: true }).click();
    await expect(held(page)).toHaveText(['rust']);
    await link.click();
    await expect(cloud).toBeHidden();
});

test('a box takes no more names than its field does, and what is refused is said at the field', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/bookmarks/new');
    await page.getByPlaceholder('Add title').fill(`Refused ${run}`);
    const box = page.getByRole('combobox', { name: 'Tags' });
    await box.pressSequentially('a,b,c,d,e,f,');
    await expect(held(page)).toHaveText(['a', 'b', 'c', 'd', 'e']);
    await expect(page.locator('.tagsdiv [aria-live]')).toHaveText('At most 5 can be added.');
    // The server says it too, of a name that is still being typed.
    await box.pressSequentially('one too many');
    await save(page, 'Add Bookmark');
    await expect(page.locator('#field-tags-error')).toHaveText('Tags: at most 5 can be added.');
    // What was typed is still in the box, and can be put right.
    await expect(box).toHaveAttribute('aria-invalid', 'true');
    await expect(held(page)).toHaveText(['a', 'b', 'c', 'd', 'e', 'one too many']);
    await page.getByRole('button', { name: 'Remove term: one too many' }).click();
    const sent = await save(page, 'Add Bookmark');
    expect(sent.tags).toBe('a, b, c, d, e');
    await expect(page.getByRole('link', { name: `Refused ${run}` })).toBeVisible();
});

test('on a phone the boxes stand below the title, and the first tick box is whole', async ({ page }) => {
    await signIn(page);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto('/admin/bookmarks/new');
    const topics = page.getByRole('group', { name: 'Topics' });
    await expect(topics).toBeVisible();
    // Covered by a box, the field can't be clicked.
    await page.getByPlaceholder('Add title').click({ timeout: 3000 });
    const place = async (what: string) => (await page.locator(what).first().boundingBox())!;
    const [title, side] = [await place('#post-body-content'), await place('#postbox-container-1')];
    expect(side.y).toBeGreaterThanOrEqual(title.y + title.height);
    const [list, first] = [await place('.categorychecklist'), await place('.categorychecklist input')];
    expect(first.y).toBeGreaterThanOrEqual(list.y);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});
