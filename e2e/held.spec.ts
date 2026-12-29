import { spawn } from 'node:child_process';
import { expect, test, type Locator, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/**
 * What somebody sees while something else is changing an account, on a site whose people are on a connection of their
 * own. Nobody waits there: what writes that account is refused at once, and everything else is made. It runs with
 * E2E_PEOPLE=apart on a server, with the command that runs one SQL statement there in E2E_SQL, as ./test-all.sh does.
 */

const HELD = "Nothing was changed: something else is changing this person's account, and isn't through yet. Try it again in a minute.";

/** Holds the account with this address in a session of its own, as a change of it does, until `free` is called. */
async function holds(email: string): Promise<() => Promise<void>> {
    // `docker exec <container> <client> … -c`: with its input open, and without the word that takes one statement.
    const [docker, exec, ...client] = (process.env.E2E_SQL ?? '').split(' ').slice(0, -1);
    if (!docker || exec !== 'exec') throw new Error('E2E_SQL is the command that runs SQL on the server the example runs on.');
    const quiet = client.includes('psql') ? [] : ['-n'];
    const session = spawn(docker, [exec, '-i', ...client, ...quiet]);
    const gone = new Promise<void>((done) => session.on('close', () => done()));
    const held = new Promise<void>((done, fails) => {
        let said = '';
        session.stdout.on('data', (piece) => {
            said += String(piece);
            if (said.includes('it is held')) done();
        });
        session.on('close', () => fails(new Error(`The account of ${email} was not held: ${said}`)));
    });
    session.stdin.write(`begin;\nselect id from accounts where email = '${email}' for update;\nselect 'it is held';\n`);
    await held;

    return async () => {
        session.stdin.end('rollback;\n');
        await gone;
    };
}

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** Presses `button`, and gives how long the answer took and its status. */
async function press(page: Page, button: Locator) {
    const answered = page.waitForResponse((response) => ['POST', 'PUT'].includes(response.request().method()));
    const began = Date.now();
    await button.click();
    const answer = await answered;

    return { status: answer.status(), took: Date.now() - began };
}

/** A change that waits for an account is given up after five seconds: whoever is answered sooner didn't wait. */
const AT_ONCE = 3000;

/** The box of a form with this name. */
const box = (page: Page, name: string) => page.locator(`#field-${name}`);

for (const [what, whose, open, button, saved] of [
    ['Profile', 'admin', (page: Page) => page.goto('/admin/profile'), 'Update Profile', 'Profile updated.'],
    [
        'Edit User',
        'hana',
        async (page: Page) => {
            await page.goto('/admin/users');
            await page.getByRole('link', { name: 'Edit Hana Hill', exact: true }).click();
        },
        'Update User',
        'User updated.',
    ],
] as const) {
    test(`${what}: the words stay, and are saved once the account is free`, async ({ page }) => {
        await signIn(page);
        await open(page);
        const name = box(page, 'name');
        await name.fill('Typed Meanwhile');

        const free = await holds(`${whose}@example.test`);
        try {
            const { took } = await press(page, page.getByRole('button', { name: button }));
            await expect(page.getByRole('alert').filter({ hasText: HELD })).toBeVisible();
            expect(took).toBeLessThan(AT_ONCE);
            await expect(name).toHaveValue('Typed Meanwhile');
        } finally {
            await free();
        }

        await press(page, page.getByRole('button', { name: button }));
        await expect(page.getByRole('status').filter({ hasText: saved })).toBeVisible();
    });
}

test('a deletion from the list says so, and deletes nobody', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/users');
    const free = await holds('fay@example.test');
    try {
        await page.getByRole('checkbox', { name: 'Select Fay Fox' }).check();
        await page.getByLabel('Select bulk action').selectOption('Delete');
        page.once('dialog', (dialog) => void dialog.accept());
        const { status, took } = await press(page, page.getByRole('button', { name: 'Apply' }));
        expect(status).toBe(503);
        expect(took).toBeLessThan(AT_ONCE);
    } finally {
        await free();
    }

    await page.goto('/admin/users');
    await expect(page.getByRole('row').filter({ hasText: 'fay@example.test' })).toBeVisible();
});

test('whoever makes a change of something else is not kept waiting by their own account', async ({ page }) => {
    await signIn(page);
    const free = await holds('admin@example.test');
    try {
        await page.goto('/admin/users');
        await page.getByRole('link', { name: 'Edit Gus Gray', exact: true }).click();
        await box(page, 'name').fill('Gus Typed');
        await saves(page, 'Update User', 'User updated.');

        await page.goto('/admin/roles/new');
        await box(page, 'name').fill('keepers');
        await saves(page, 'Add Role', 'Role added.');

        await page.goto('/admin/settings/reminders');
        await page.getByLabel('Remind about old drafts').check();
        await box(page, 'every').selectOption('day');
        await page.getByLabel('Your password').fill(PASSWORD);
        await saves(page, 'Save Changes', 'Settings saved.');
    } finally {
        await free();
    }
});

/** Presses the button, and sees that it is `saved` without a wait. */
async function saves(page: Page, button: string, saved: string) {
    const { took } = await press(page, page.getByRole('button', { name: button }));
    expect(took).toBeLessThan(AT_ONCE);
    await expect(page.getByRole('status').filter({ hasText: saved })).toBeVisible();
}
