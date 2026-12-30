import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { onDisk } from './on-disk';
import { save } from './saves';
import { editorStands } from './still';

/**
 * What the example site's own packages add to the admin: a step after the password (a watchword), sections on Profile
 * and Edit User, and a settings screen. The admin draws all three from data, in a file of its own.
 */

async function signIn(page: Page, email: string) {
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
}

async function signOut(page: Page) {
    await page.context().clearCookies();
}

/** Every problem the page's policy or a script had. */
function problems(page: Page): string[] {
    const heard: string[] = [];
    page.on('pageerror', (error) => heard.push(String(error)));
    page.on('console', (message) => {
        if (/Content.Security.Policy|Refused to/i.test(message.text())) heard.push(message.text());
    });

    return heard;
}

test('a word is set up on Profile, asked for at the next sign-in, and taken away by a manager', async ({ page }) => {
    const heard = problems(page);
    await signIn(page, 'cara@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/profile');
    const section = page.getByRole('region', { name: 'Watchword' });
    await expect(section.getByRole('heading', { name: 'Watchword' })).toBeVisible();

    // What is wrong is said at its field, and what was typed stays.
    await section.getByLabel('Watchword', { exact: true }).fill('short');
    await section.getByLabel('Watchword', { exact: true }).press('Enter');
    await expect(section.getByRole('alert')).toHaveText('A watchword has 6 letters or more, and no spaces.');
    await expect(section.getByLabel('Watchword', { exact: true })).toHaveValue('short');
    await expect(section.getByLabel('Watchword', { exact: true })).toBeFocused();
    await section.getByLabel('Watchword', { exact: true }).fill('marmalade');
    await section.getByRole('button', { name: 'Set watchword' }).click();
    await expect(section.getByRole('status')).toContainText('Your watchword is set.');
    await expect(section.getByRole('button', { name: 'Remove' })).toBeVisible();
    // This session goes on.
    await page.goto('/admin/profile');
    await expect(section.getByText('Set', { exact: true })).toBeVisible();

    await signOut(page);
    await signIn(page, 'cara@example.test');
    await expect(page).toHaveURL('/admin/login/code');
    await expect(page.getByRole('heading', { name: "Verify it's you" })).toBeVisible();
    await expect(page).toHaveTitle(/Verify it's you/);
    const code = page.getByLabel('Code');
    await expect(code).toBeFocused();
    await expect(code).toHaveAttribute('autocomplete', 'one-time-code');
    // The admin is closed meanwhile: its address leads back to signing in.
    const other = await page.context().newPage();
    await other.goto('/admin/profile');
    await expect(other).toHaveURL('/admin/login');
    await other.close();

    await code.fill('marmelade');
    await page.getByRole('button', { name: 'Verify' }).click();
    await expect(page.getByRole('alert')).toHaveText("That code isn't right.");
    await expect(code).toHaveValue('');
    await expect(code).toBeFocused();
    await code.fill('marmalade');
    await code.press('Enter');
    await expect(page.locator('#adminmenu')).toBeVisible();
    // They land where they were going: the page the other tab asked for.
    await expect(page).toHaveURL('/admin/profile');

    // A manager takes it away. The password is asked for in the page, each time.
    await signOut(page);
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/users?s=cara');
    await page.getByRole('link', { name: 'Cara Cole' }).first().click();
    page.on('dialog', (dialog) => void dialog.accept());
    await section.getByRole('button', { name: 'Remove it for them' }).click();
    await section.getByLabel('Your password').fill('not it');
    await section.getByRole('button', { name: 'Confirm' }).click();
    await expect(section.getByRole('alert')).toHaveText("That isn't your password.");
    await section.getByLabel('Your password').fill(PASSWORD);
    await section.getByRole('button', { name: 'Confirm' }).click();
    await expect(section.getByRole('status')).toHaveText('The watchword was removed.');
    await expect(section.getByText('Not set')).toBeVisible();
    await signOut(page);
    await signIn(page, 'cara@example.test');
    await expect(page).toHaveURL('/admin');
    expect(heard).toEqual([]);
});

test('a sign-in can be left at the code page and begun again', async ({ page }) => {
    await signIn(page, 'dev@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/profile');
    const section = page.getByRole('region', { name: 'Watchword' });
    await section.getByLabel('Watchword', { exact: true }).fill('marmalade');
    await section.getByRole('button', { name: 'Set watchword' }).click();
    await expect(section.getByRole('status')).toBeVisible();
    await signOut(page);
    await signIn(page, 'dev@example.test');
    await page.getByRole('link', { name: 'Back to log in' }).click();
    await expect(page.getByLabel('Email Address')).toBeVisible();

    await signIn(page, 'dev@example.test');
    await page.getByLabel('Code').fill('marmalade');
    await page.getByRole('button', { name: 'Verify' }).click();
    await expect(page.locator('#adminmenu')).toBeVisible();
    await page.goto('/admin/profile');
    page.on('dialog', (dialog) => void dialog.accept());
    await section.getByRole('button', { name: 'Remove' }).click();
    await section.getByLabel('Your password').fill(PASSWORD);
    await section.getByRole('button', { name: 'Confirm' }).click();
    await expect(section.getByRole('status')).toHaveText('The watchword was removed.');
});

/** Adds an administrator of the test's own, since nobody else signs in with a watchword, and signs them in. */
async function ownAdministrator(page: Page, name: string) {
    const email = `${name.toLowerCase().replace(' ', '-')}@example.test`;
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/users/new');
    await page.getByLabel('Name').fill(name);
    await page.getByLabel('Email').fill(email);
    await page.locator('#field-password').fill(PASSWORD);
    await page.locator('#field-role').selectOption('administrator');
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.getByRole('status')).toHaveText('User added.');
    await signOut(page);
    await signIn(page, email);
    await expect(page).toHaveURL('/admin');

    return email;
}

/** They leave as they came. */
async function removed(page: Page, name: string, email: string) {
    await signOut(page);
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto(`/admin/users?s=${email}`);
    await page.getByRole('checkbox', { name: `Select ${name}` }).check();
    await page.getByLabel('Select bulk action').selectOption('Delete');
    await page.getByRole('button', { name: 'Apply' }).click();
    await page.getByRole('button', { name: 'Confirm Deletion' }).click();
    await expect(page.getByRole('status')).toHaveText('1 user deleted.');
}

/** Gives the person on Profile another word than the one they have. */
async function anotherWord(page: Page, word: string) {
    const section = page.getByRole('region', { name: 'Watchword' });
    await page.goto('/admin/profile');
    page.once('dialog', (dialog) => void dialog.accept());
    await section.getByRole('button', { name: 'Remove' }).click();
    await section.getByLabel('Your password').fill(PASSWORD);
    await section.getByRole('button', { name: 'Confirm' }).click();
    await expect(section.getByRole('status')).toHaveText('The watchword was removed.');
    await firstWord(page, word);
}

async function firstWord(page: Page, word: string) {
    const section = page.getByRole('region', { name: 'Watchword' });
    await page.goto('/admin/profile');
    await section.getByLabel('Watchword', { exact: true }).fill(word);
    await section.getByRole('button', { name: 'Set watchword' }).click();
    await expect(section.getByRole('status')).toContainText('Your watchword is set.');
}

test('another word ends what the last one let in: an open form says so, and goes on once the new one is typed', async ({
    page,
    browser,
    browserName,
}) => {
    const name = `Uma ${browserName}-${Date.now().toString(36)}`;
    const email = await ownAdministrator(page, name);
    await firstWord(page, 'marmalade');

    // Another browser of hers, with a form open.
    const elsewhere = await browser.newContext();
    const form = await elsewhere.newPage();
    const heard = problems(form);
    await form.clock.install();
    await signIn(form, email);
    await form.getByLabel('Code').fill('marmalade');
    await form.getByRole('button', { name: 'Verify' }).click();
    await expect(form.locator('#adminmenu')).toBeVisible();
    await form.goto('/admin/signs/new');
    await form.getByRole('textbox', { name: 'Room' }).fill(name);
    const words = form.getByLabel('Words');
    await words.fill('Knock.');
    await editorStands(form);
    await form.getByRole('button', { name: 'Add Sign' }).click();
    await expect(form.locator('.notice-success')).toBeVisible();
    await form.goto('/admin/signs');
    await form.getByRole('link', { name: `Edit ${name}`, exact: true }).click();
    await expect(words).toHaveValue('Knock.');
    await editorStands(form);
    const address = new URL(form.url()).pathname;

    // The autosave is refused, and nothing of what was typed is gone.
    const said = form.locator('.autosave-message');
    const minute = async () => {
        await form.clock.runFor(100);
        await form.clock.runFor(61_000);
    };
    await anotherWord(page, 'damsonjam');
    await words.fill('Knock twice.');
    await minute();
    await expect(said).toHaveText(
        'A code is needed first, so what you type is not being kept. Type it in another tab, and go on here.',
    );
    await expect(words).toHaveValue('Knock twice.');

    // In another tab the new word is asked for, and the old one is none.
    const other = await elsewhere.newPage();
    await other.goto('/admin');
    await expect(other).toHaveURL('/admin/login/code');
    await other.getByLabel('Code').fill('marmalade');
    await other.getByRole('button', { name: 'Verify' }).click();
    await expect(other.getByRole('alert')).toHaveText("That code isn't right.");
    await other.getByLabel('Code').fill('damsonjam');
    await other.getByRole('button', { name: 'Verify' }).click();
    await expect(other.locator('#adminmenu')).toBeVisible();
    await other.close();
    await minute();
    await expect(said).toHaveText(/^Draft saved at /);
    await form.getByRole('button', { name: 'Update Sign' }).click();
    await expect(form.locator('.notice-success')).toHaveText('Sign updated.');

    // A save says it too, and the page stays with what was typed since. The link leads to where the code is typed.
    await words.fill('Knock three times.');
    await minute();
    await expect(said).toHaveText(/^Draft saved at /);
    await words.fill('Knock four times.');
    await anotherWord(page, 'quincejelly');
    const first = form.locator('.lost').getByRole('alert');
    for (const _ of [1, 2]) {
        await form.getByRole('button', { name: 'Update Sign' }).click();
        await expect(first).toContainText(
            'A code is needed first, so nothing was saved. Type it in another tab, then press the button here once more.',
        );
        await expect(form).toHaveURL(address);
        await expect(words).toHaveValue('Knock four times.');
    }
    const [asks] = await Promise.all([form.waitForEvent('popup', { timeout: 20_000 }), first.getByRole('link', { name: 'Type the code' }).click()]);
    await expect(asks).toHaveURL('/admin/login/code');
    await asks.getByLabel('Code').fill('quincejelly');
    await asks.getByRole('button', { name: 'Verify' }).click();
    await expect(asks.locator('#adminmenu')).toBeVisible();
    await asks.close();
    await save(form, 'Update Sign');
    await expect(form.locator('.notice-success')).toHaveText('Sign updated.');
    await expect(first).toHaveCount(0);
    await form.goto(address);
    await expect(words).toHaveValue('Knock four times.');

    // A button of a package's section says which of the two it is as well: they are signed in, and a code is needed.
    await form.goto('/admin/profile');
    await anotherWord(page, 'plumbutter');
    const section = form.getByRole('region', { name: 'Watchword' });
    form.on('dialog', (dialog) => void dialog.accept());
    await section.getByRole('button', { name: 'Remove' }).click();
    await section.getByLabel('Your password').fill(PASSWORD);
    await section.getByRole('button', { name: 'Confirm' }).click();
    await expect(section.getByRole('alert')).toHaveText(
        'A code is needed first, so nothing was changed. Type it in another tab, then press the button here once more.',
    );
    await elsewhere.clearCookies();
    await section.getByRole('button', { name: 'Remove' }).click();
    await expect(section.getByRole('alert')).toHaveText(
        'You are signed out, so nothing was changed. Sign in again in another tab, then press the button here once more.',
    );
    expect(heard).toEqual([]);
    await elsewhere.close();

    // The browser the word was set in was never asked.
    await page.goto('/admin/profile');
    await page.getByLabel('Name').fill(`${name} the First`);
    await page.getByRole('button', { name: 'Update Profile' }).click();
    await expect(page.getByRole('status').first()).toHaveText('Profile updated.');
    await removed(page, `${name} the First`, email);
});

test("another word is asked for before a page of a package's own is changed or opened, and leads back to it", async ({
    page,
    browser,
    browserName,
}) => {
    const name = `Noa ${browserName}-${Date.now().toString(36)}`;
    const email = await ownAdministrator(page, name);
    await firstWord(page, 'marmalade');
    const elsewhere = await browser.newContext();
    const plan = await elsewhere.newPage();
    const heard: string[] = [];
    plan.on('pageerror', (error) => heard.push(String(error)));
    const typed = async (word: string) => {
        await expect(plan).toHaveURL('/admin/login/code');
        await expect(plan.locator('.floor-desks, #adminmenu')).toHaveCount(0);
        await plan.getByLabel('Code').fill(word);
        await plan.getByRole('button', { name: 'Verify' }).click();
    };
    const seated = async () => {
        await plan.getByLabel('Name', { exact: true }).fill(name);
        await plan.getByLabel('Desk', { exact: true }).fill('6');
        await plan.getByRole('button', { name: 'Give them this desk' }).click();
    };
    const drawn = async (floor: number) => {
        await expect(plan).toHaveURL(`/admin/floor-plan/${floor}`);
        await expect(plan.getByRole('heading', { level: 1 })).toHaveText(`Floor ${floor}`);
        await expect(plan.locator('body')).toHaveClass(/has-floor-plan/);
    };
    await signIn(plan, email);
    await typed('marmalade');
    await expect(plan.locator('#adminmenu')).toBeVisible();
    await plan.goto('/admin/floor-plan/2');
    await drawn(2);

    // Its form changes nothing before the new word.
    await anotherWord(page, 'damsonjam');
    await seated();
    await typed('damsonjam');
    await drawn(2);
    await expect(plan.locator('.floor-desks li').nth(5)).not.toContainText(name);
    await seated();
    await expect(plan.locator('.notice')).toContainText(`${name} has desk 6.`);
    await expect(plan.locator('.floor-desks li').nth(5)).toContainText(name);

    // Once a change was refused, each page asks: the one with HTML of its own, and the one that a card draws.
    for (const [word, address] of [
        ['quincejelly', '/admin/floor-plan/1'],
        ['plumbutter', '/admin/cupboard'],
    ] as const) {
        await plan.goto('/admin/floor-plan/2');
        await anotherWord(page, word);
        await seated();
        await expect(plan).toHaveURL('/admin/login/code');
        await plan.goto(address);
        await typed(word);
        if (address === '/admin/cupboard') {
            await expect(plan).toHaveURL(address);
            await expect(plan.locator('tr', { hasText: 'pens' })).toBeVisible();
        } else {
            await drawn(1);
        }
    }
    expect(heard).toEqual([]);
    await elsewhere.close();
    await removed(page, name, email);
});

/** One dark square. */
const PNG = Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==',
    'base64',
);

test('the library opens for a form once the code is right, and its pictures come from where they are kept', async ({
    page,
    browserName,
}) => {
    const heard = problems(page);
    const run = `${browserName}-${Date.now().toString(36)}`;
    const email = await ownAdministrator(page, `Ivy ${run}`);
    await firstWord(page, 'marmalade');
    await signOut(page);

    // The form was asked for first, so the code leads to it.
    await page.goto('/admin/covers/new');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page).toHaveURL('/admin/login/code');
    const pick = '/admin/files/pick?pictures=1';
    const asked = () => page.evaluate(async (at) => (await fetch(at, { headers: { Accept: 'application/json' } })).status, pick);
    expect(await asked()).toBe(401);
    await page.getByLabel('Code').fill('marmalade');
    await page.getByRole('button', { name: 'Verify' }).click();
    await expect(page).toHaveURL('/admin/covers/new');
    expect(await asked()).toBe(200);

    // The page has the policy of a page with pictures from the other site, not the code page's.
    const picture = page.getByRole('group', { name: 'Picture', exact: true });
    await picture.getByRole('button', { name: 'Set picture' }).click();
    const dialog = page.getByRole('dialog', { name: 'Picture' });
    await dialog.getByRole('tab', { name: 'Upload files' }).click();
    await dialog
        .locator('input[type=file]')
        .setInputFiles(onDisk(`far-ivy-${run}.png`, PNG));
    await dialog.getByRole('button', { name: 'Set picture', exact: true }).click();
    await expect(picture.locator('img')).toHaveAttribute('src', /^http:\/\/localhost:8765\/kept\//);
    await expect.poll(() => picture.locator('img').evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(1);
    await page.getByLabel('Name').fill(`Ivy's ${run}`);
    await page.getByRole('button', { name: 'Add Cover' }).click();
    await expect(page.getByRole('status')).toBeVisible();
    expect(heard).toEqual([]);

    await removed(page, `Ivy ${run}`, email);
});

test('a section that has nothing to do with signing in', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/profile');
    const section = page.getByRole('region', { name: 'Signature' });
    const line = section.getByLabel('Signature', { exact: true });
    await line.fill('Yours, <b>Ada</b>');
    await section.getByRole('button', { name: 'Save signature' }).click();
    await expect(section.getByRole('status')).toHaveText('Signature saved.');
    await page.reload();
    await expect(line).toHaveValue('Yours, <b>Ada</b>');
    // The form over it is a form of its own.
    await page.getByRole('button', { name: 'Update Profile' }).click();
    await expect(page.getByRole('status').first()).toContainText('updated');
    await expect(line).toHaveValue('Yours, <b>Ada</b>');
});

test('a settings screen shows a field for the choices it is for', async ({ page }) => {
    const heard = problems(page);
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/notes');
    await page.locator('#adminmenu').getByRole('link', { name: 'Reminders' }).click();
    await expect(page.getByRole('heading', { name: 'Reminders', level: 1 })).toBeVisible();
    const reminds = page.getByLabel('Remind about old drafts');
    const every = page.getByLabel('How often');
    const days = page.getByLabel('How many days');
    await reminds.uncheck();
    await expect(every).toBeHidden();
    await reminds.check();
    // The boxes of a list stand under one another.
    const [admin, editor] = [await page.getByLabel('Administrator').boundingBox(), await page.getByLabel('Editor').boundingBox()];
    expect(editor!.y).toBeGreaterThanOrEqual(admin!.y + admin!.height);
    expect(Math.abs(editor!.x - admin!.x)).toBeLessThan(1);
    // Another engine may have been here before, and what it saved is kept.
    await every.selectOption('Every week');
    await expect(days).toBeHidden();
    await every.selectOption('Every few days');
    await days.fill('0');
    await page.getByLabel('Editor').check();
    // This screen takes the person's own password with each save. It is said beside its box, and nothing typed is lost.
    const password = page.getByLabel('Your password');
    const alert = page.getByRole('alert').filter({ hasText: /./ });
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(alert).toHaveText('Type your password to go on.');
    await expect(password).toBeFocused();
    await password.fill('not theirs');
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(alert).toHaveText("That isn't your password.");
    await expect(password).toHaveValue('');
    await expect(days).toHaveValue('0');
    await password.fill(PASSWORD);
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(alert).toHaveText("How many days can't be less than 1.");
    await expect(password).toHaveValue('');
    await expect(days).toHaveValue('0');
    await expect(page.getByLabel('Editor')).toBeChecked();
    await days.fill('5');
    await password.fill(PASSWORD);
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(page.getByRole('status')).toHaveText('Settings saved.');
    await page.reload();
    await expect(days).toHaveValue('5');
    await expect(page.getByLabel('Editor')).toBeChecked();
    await reminds.uncheck();
    // Enter in the box saves, as in any form.
    await password.fill(PASSWORD);
    await password.press('Enter');
    await expect(page.getByRole('status')).toHaveText('Settings saved.');
    expect(heard).toEqual([]);
});

test('only the pages that show what a package adds fetch the file that draws it', async ({ page }) => {
    const files: string[] = [];
    page.on('request', (request) => {
        const file = new URL(request.url()).pathname.split('/').at(-1)!;
        if (file.endsWith('.js')) files.push(file);
    });
    await signIn(page, 'admin@example.test');
    // The Dashboard shows the boxes that packages add.
    await expect(page.getByRole('heading', { name: 'Weather' })).toBeVisible();
    expect(files.filter((name) => name === 'panels.js')).toHaveLength(1);
    files.length = 0;
    for (const path of ['/admin/users', '/admin/roles', '/admin/notes']) {
        await page.goto(path);
        await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
    }
    expect(files).not.toContain('panels.js');
    await page.goto('/admin/profile');
    await expect(page.getByRole('region', { name: 'Signature' })).toBeVisible();
    expect(files.filter((name) => name === 'panels.js')).toHaveLength(1);
});

/**
 * A box of the type `number` is empty to a script that asks it for what it can't read, which is another text in each
 * engine, and the wheel changes it in one of them. So what is typed here has to reach the server and stand in the box.
 */
test('a number is typed into a box that sends what was typed, on a form and on a settings screen', async ({ page }) => {
    const heard = problems(page);
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/tasks/new');
    const minutes = page.getByLabel('How many minutes it takes');
    await expect(minutes).toHaveAttribute('type', 'text');
    await expect(minutes).toHaveAttribute('inputmode', 'numeric');
    // As narrow as WordPress's boxes for a number.
    expect((await minutes.boundingBox())!.width).toBeLessThan(100);
    const title = page.getByLabel('Title');
    await title.fill('Counted');
    await page.locator('#field-kind').selectOption('call');
    await page.locator('#field-owner').selectOption({ index: 1 });
    const add = page.getByRole('button', { name: 'Add Task' });
    const alert = page.locator('.field-error').filter({ hasText: /./ });
    for (const [typed, said] of [
        ['1,000', 'Enter a whole number for How many minutes it takes, in the digits 0 to 9.'],
        ['ten', 'Enter a whole number for How many minutes it takes, in the digits 0 to 9.'],
        ['2.5', 'Enter a whole number for How many minutes it takes, in the digits 0 to 9.'],
        ['0', "How many minutes it takes can't be less than 1."],
        ['99999999999999999999999999', "How many minutes it takes can't be more than 1440."],
    ] as const) {
        await minutes.fill('');
        await minutes.pressSequentially(typed);
        await add.click();
        await expect(alert).toHaveText(said);
        await expect(minutes).toHaveValue(typed);
        await expect(minutes).toHaveAttribute('aria-invalid', 'true');
    }
    await minutes.fill('45');
    await minutes.focus();
    await minutes.hover();
    await page.mouse.wheel(0, 200);
    await expect(minutes).toHaveValue('45');
    await add.click();
    await expect(page.getByRole('heading', { name: 'Edit Task', level: 1 })).toBeVisible();
    await expect(minutes).toHaveValue('45');

    // What a record holds from before the range is shown, and kept while nobody changes it.
    await page.goto('/admin/tasks/0/edit');
    await expect(minutes).toHaveValue('9000');
    await page.getByRole('button', { name: 'Update Task' }).click();
    await expect(page.getByText('Task updated.')).toBeVisible();
    await expect(minutes).toHaveValue('9000');

    // A settings screen is drawn by a script of its own.
    await page.goto('/admin/settings/reminders');
    await page.getByLabel('Remind about old drafts').check();
    await page.getByLabel('How often').selectOption('Every few days');
    const days = page.getByLabel('How many days');
    await expect(days).toHaveAttribute('type', 'text');
    await expect(days).toHaveAttribute('inputmode', 'numeric');
    expect((await days.boundingBox())!.width).toBeLessThan(100);
    await days.fill('1,5');
    await page.getByLabel('Your password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Save Changes' }).click();
    await expect(page.getByRole('alert').filter({ hasText: /./ })).toHaveText(
        'Enter a whole number for How many days, in the digits 0 to 9.',
    );
    await expect(days).toHaveValue('1,5');
    expect(heard).toEqual([]);
});
