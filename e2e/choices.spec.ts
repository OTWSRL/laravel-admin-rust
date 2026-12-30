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

/** What a choice shows as chosen: the text of the option the box stands on. */
const showing = (page: Page, key: string) =>
    page.locator(`#field-${key}`).evaluate((box: HTMLSelectElement) => box.selectedOptions[0]?.textContent ?? null);

/** A title no earlier run of these tests left behind: the tasks are kept while the server runs. */
const run = Date.now().toString(36);

test('a choice that has to be made starts on none, and what the form shows is what it sends', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/tasks/new');
    await expect(page.getByRole('heading', { name: 'Add Task', level: 1 })).toBeVisible();
    const title = `Untouched ${run}`;
    await page.getByLabel('Title').fill(title);

    // Neither box stands on a choice nobody made: a kind among three, an owner among a hundred.
    for (const key of ['kind', 'owner']) {
        await expect(page.locator(`#field-${key}`)).toHaveValue('');
        expect(await showing(page, key)).toBe('—');
    }
    // Saved as it stands, the form sends what it shows, and each choice says it has to be made.
    let sent = await save(page, 'Add Task');
    expect([sent.kind, sent.owner]).toEqual(['', '']);
    await expect(page.getByText('Kind is required.')).toBeVisible();
    await expect(page.getByText('Owner is required.')).toBeVisible();
    await expect(page.getByLabel('Title')).toHaveValue(title);

    // The first choice of each is one that can be made, and is the one that is sent.
    await page.locator('#field-kind').selectOption({ index: 1 });
    await page.locator('#field-owner').selectOption({ index: 1 });
    expect([await showing(page, 'kind'), await showing(page, 'owner')]).toEqual(['A call', 'Ada Allen']);
    sent = await save(page, 'Add Task');
    expect([sent.kind, sent.owner]).toEqual(['call', '1']);

    // Its edit form holds both, shows both, and no longer offers "none" for what has to be chosen.
    await expect(page.getByRole('heading', { name: 'Edit Task', level: 1 })).toBeVisible();
    await expect(page.locator('#field-kind')).toHaveValue('call');
    await expect(page.locator('#field-owner')).toHaveValue('1');
    expect([await showing(page, 'kind'), await showing(page, 'owner')]).toEqual(['A call', 'Ada Allen']);
    await expect(page.locator('#field-kind option[value=""]')).toHaveCount(0);
    await expect(page.locator('#field-owner option[value=""]')).toHaveCount(0);
});

test('the one choice a search finds can be chosen, with the pointer and with the keys', async ({ page }) => {
    await signIn(page);
    for (const how of ['pointer', 'keys']) {
        await page.goto('/admin/tasks/new');
        const title = `One found, by ${how} ${run}`;
        await page.getByLabel('Title').fill(title);
        await page.locator('#field-kind').selectOption('letter');
        await page.getByRole('searchbox', { name: 'Search Owner' }).fill('Grace Hopper');
        await expect(page.locator('.admin-lookup-said')).toHaveText('1 found.');
        // Nothing is chosen by the search itself.
        await expect(page.locator('#field-owner')).toHaveValue('');
        expect(await showing(page, 'owner')).toBe('—');
        if (how === 'pointer') {
            await page.locator('#field-owner').selectOption({ label: 'Grace Hopper' });
        } else {
            await page.locator('#field-owner').focus();
            await page.keyboard.type('Grace');
        }
        expect(await showing(page, 'owner')).toBe('Grace Hopper');
        const sent = await save(page, 'Add Task');
        expect(sent.owner).not.toBe('');
        await expect(page.getByRole('heading', { name: 'Edit Task', level: 1 })).toBeVisible();
        await expect(page.getByLabel('Title')).toHaveValue(title);
    }
});

test('whoever adds a task goes on in its form, which says what became of it', async ({ page }) => {
    const asked: string[] = [];
    page.on('dialog', (dialog) => {
        asked.push(dialog.message());
        void dialog.accept();
    });
    await signIn(page);
    await page.goto('/admin/tasks/new');
    const title = `Goes on ${run}`;
    await page.getByLabel('Title').fill(title);
    await page.locator('#field-kind').selectOption('call');
    await page.locator('#field-owner').selectOption({ label: 'Ada Allen' });
    await save(page, 'Add Task');
    const said = page.getByRole('status');
    await expect(said).toHaveText('Task added, and given to Ada Allen.');
    await expect(page).toHaveURL(/\/admin\/tasks\/\d+\/edit$/);
    const form = page.url();

    // It is the form of that task now: a save changes it, and adds none.
    await page.locator('#field-owner').selectOption({ label: 'Ada Bartik' });
    await save(page, 'Update Task');
    await expect(said).toHaveText('Task handed to Ada Bartik.');
    await page.getByLabel('Title').fill(`${title}, today`);
    await save(page, 'Update Task');
    await expect(said).toHaveText('Task updated.');
    await expect(page).toHaveURL(form);
    // Nothing typed is left behind, and the step back leads to the form that adds one.
    await page.getByRole('link', { name: 'All Tasks' }).click();
    await expect(page.getByRole('heading', { name: 'Tasks', level: 1 })).toBeVisible();
    await expect(page.locator('.row-title', { hasText: title })).toHaveCount(1);
    expect(asked).toEqual([]);
});

test('a choice that may be left open stays open when nothing is chosen', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/notes/new');
    const title = `Nobody's ${run}`;
    await page.getByPlaceholder('Add title').fill(title);
    await expect(page.locator('#field-owner')).toHaveValue('');
    expect(await showing(page, 'owner')).toBe('—');
    const sent = await save(page, 'Publish');
    expect(sent.owner).toBe('');
    await page.getByRole('link', { name: title }).first().click();
    await expect(page.getByRole('heading', { name: 'Edit Note', level: 1 })).toBeVisible();
    await expect(page.locator('#field-owner')).toHaveValue('');
    expect(await showing(page, 'owner')).toBe('—');
});

test('a choice the record holds that is no option any more is what the box shows, and it is kept', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/tasks');
    await page.getByRole('link', { name: 'An old task' }).first().click();
    await expect(page.getByRole('heading', { name: 'Edit Task', level: 1 })).toBeVisible();
    // "A fax" stopped being a kind. The box stands on what the form holds, as itself, and on none of the
    // kinds there are now.
    await expect(page.locator('#field-kind')).toHaveValue('fax');
    expect(await showing(page, 'kind')).toBe('fax');
    // Saved as it stands, the form sends what it shows, and the record keeps its kind.
    const sent = await save(page, 'Update Task');
    expect(sent.kind).toBe('fax');
    await expect(page.getByText('Task updated.')).toBeVisible();
    await expect(page.getByText('Choose one of the options for Kind.')).toHaveCount(0);
    await expect(page.locator('#field-kind')).toHaveValue('fax');
});

test('a record opens under its id as it is spelled, and under no other spelling of that number', async ({ page }) => {
    await signIn(page);
    for (const resource of ['tasks', 'notes']) {
        expect((await page.request.get(`/admin/${resource}/0/edit`)).status()).toBe(200);
        // Each of these is 0 to a plain reading of a number: one record under four addresses, where a rule
        // that goes by an id's text would see four records.
        for (const other of ['00', '000', '+0', '%2B0']) {
            expect((await page.request.get(`/admin/${resource}/${other}/edit`)).status(), `${resource} ${other}`).toBe(404);
        }
    }
});
