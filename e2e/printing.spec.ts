import { expect, test, type BrowserContext, type Page, type Route } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/**
 * What a resource may have beside its list and its form, with the example site's printers: fields that show for a
 * choice, the person's password with each change, a card with buttons under a form and under a list, a page for a
 * record that is looked at, and HTML from elsewhere in a frame that does nothing.
 */

async function signIn(page: Page) {
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page).toHaveURL('/admin');
}

/** A name no other test, and no other engine's run of the same test, gave a printer. */
const named = (name: string) => `${name} ${Date.now()}`;

/** Adds a printer with a name of its own and opens its form. */
async function addPrinter(page: Page, name: string) {
    await page.goto('/admin/printers/new');
    await page.getByLabel('Name').fill(name);
    await page.getByLabel('Your password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Add Printer' }).click();
    await expect(page).toHaveURL('/admin/printers');
    // The newest is on the last page, which is where a page past the end leads.
    await page.goto('/admin/printers?paged=99');
    await page.getByRole('link', { name: `Edit ${name}` }).click();
    await expect(page.getByLabel('Name')).toHaveValue(name);
}

test('a form has the fields of the choice made, and takes the password with each change', async ({ page }) => {
    const hall = named('Hall');
    // The form's own: a card under it has a place for what it says, too.
    const alert = page.locator('form').first().getByRole('alert');
    await signIn(page);
    await page.goto('/admin/printers/new');
    const address = page.getByLabel('Address');
    await expect(page.getByLabel('Connected by')).toHaveValue('usb');
    await expect(address).toHaveCount(0);
    await page.getByLabel('Name').fill(hall);
    await page.getByLabel('Connected by').selectOption('network');
    await address.fill('10.0.0.9');
    await page.getByLabel('PIN').fill('4711');
    await page.getByLabel('Connected by').selectOption('usb');
    await expect(address).toHaveCount(0);
    // What was typed is there when the choice comes back.
    await page.getByLabel('Connected by').selectOption('network');
    await expect(address).toHaveValue('10.0.0.9');

    const add = page.getByRole('button', { name: 'Add Printer' });
    const password = page.getByLabel('Your password');
    await expect(password).toHaveAttribute('autocomplete', 'current-password');
    await add.click();
    await expect(alert).toHaveText('Type your password to go on.');
    await expect(address).toHaveValue('10.0.0.9');
    await password.fill('not it');
    await page.getByLabel('PIN').fill('4711');
    await add.click();
    await expect(alert).toHaveText("That isn't your password.");
    await expect(password).toHaveValue('');
    await password.fill(PASSWORD);
    await page.getByLabel('PIN').fill('4711');
    await add.click();
    await expect(page.getByRole('status')).toHaveText(/Printer added/);

    await page.getByRole('link', { name: `Edit ${hall}` }).click();
    // It is settled how a printer is connected, and its fields are there all the same.
    await expect(page.getByLabel('Connected by')).toBeDisabled();
    await expect(address).toHaveValue('10.0.0.9');
    await expect(page.getByText("this site's mail reaches nobody")).toBeVisible();
    // Deleting it from its own form takes the password too, and says so there. The page shows the PIN, so it asks
    // whether that is meant by itself.
    const sure = page.getByRole('dialog', { name: 'Delete' });
    await page.getByRole('button', { name: 'Delete' }).click();
    await sure.getByRole('button', { name: 'Cancel' }).click();
    await expect(sure).toHaveCount(0);
    await page.getByRole('button', { name: 'Delete' }).click();
    await page.keyboard.press('Escape');
    await expect(sure).toHaveCount(0);
    await expect(alert).toHaveCount(0);
    await page.getByRole('button', { name: 'Delete' }).click();
    await sure.getByRole('button', { name: 'OK' }).click();
    await expect(alert).toHaveText('Type your password to go on.');
    await expect(page).toHaveURL(/\/admin\/printers\/\d+\/edit$/);
    await password.fill(PASSWORD);
    await page.getByRole('button', { name: 'Delete' }).click();
    await sure.getByRole('button', { name: 'OK' }).click();
    await expect(page.getByRole('status')).toHaveText(/Printers deleted: 1/);
});

test('a list asks for the password before it deletes', async ({ page }) => {
    await signIn(page);
    const both = [named('Attic'), named('Cellar')];
    for (const name of both) await addPrinter(page, name);
    await page.goto('/admin/printers');
    page.on('dialog', (dialog) => void dialog.accept());
    for (const name of both) await page.getByRole('checkbox', { name }).check();
    await page.getByLabel('Select bulk action').selectOption({ label: 'Delete' });
    await page.getByRole('button', { name: 'Apply' }).click();
    const password = page.getByLabel('Type your password to go on with Delete for 2 printers.');
    await expect(password).toBeFocused();
    // Nothing has happened yet, and Cancel leaves it so.
    await page.getByRole('button', { name: 'Cancel' }).click();
    await expect(password).toHaveCount(0);
    await page.getByRole('button', { name: 'Apply' }).click();
    await password.fill('not it');
    await password.press('Enter');
    await expect(page.getByRole('alert')).toHaveText("That isn't your password.");
    await expect(page.getByRole('link', { name: `Edit ${both[0]}` })).toBeVisible();
    await password.fill(PASSWORD);
    await password.press('Enter');
    await expect(page.getByRole('status')).toHaveText(/Printers deleted: 2/);
    await expect(password).toHaveCount(0);
    await expect(page.getByRole('link', { name: `Edit ${both[0]}` })).toHaveCount(0);
});

test('a card under a form does its work, and a record that is looked at has a page', async ({ page }) => {
    await signIn(page);
    await addPrinter(page, named('Desk'));
    const card = page.getByRole('region', { name: 'Printer' });
    await card.getByLabel('What it says').fill('');
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByRole('alert')).toHaveText('Say what to print.');
    await card.getByLabel('What it says').fill('<h1>Hello from the desk</h1>');
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByRole('status')).toHaveText('Printed.');

    await page.goto('/admin/print-jobs');
    await page.getByRole('link', { name: /^View Job/ }).first().click();
    await expect(page.getByRole('heading', { name: 'Print job', exact: true, level: 1 })).toBeVisible();
    // What somebody wrote is a text, whatever it is.
    await expect(page.getByRole('group', { name: 'The page as it was sent' })).toHaveText('<h1>Hello from the desk</h1>');
    await page.getByRole('link', { name: 'Back to Print Jobs' }).click();

    page.on('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Forget every job' }).click();
    await expect(page.getByRole('status')).toHaveText(/Every print job is forgotten/);
    await expect(page.getByText('No print jobs found.')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Forget every job' })).toHaveCount(0);
});

/** Prints `text` as a test page of a printer of its own, and opens the job's page. */
async function print(page: Page, text: string) {
    await addPrinter(page, named('Odd'));
    const card = page.getByRole('region', { name: 'Printer' });
    await card.getByLabel('What it says').fill(text);
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByRole('status')).toHaveText('Printed.');
    await page.goto('/admin/print-jobs');
    await page.getByRole('link', { name: /^View Job/ }).first().click();
    await expect(page.getByRole('heading', { name: 'Print job', exact: true, level: 1 })).toBeVisible();
}

test('what a button of a card said goes once the form over it is saved', async ({ page }) => {
    await signIn(page);
    await addPrinter(page, named('Said'));
    const card = page.getByRole('region', { name: 'Printer' });
    const [says, print] = [card.getByLabel('What it says'), card.getByRole('button', { name: 'Print', exact: true })];
    const [wrong, right] = [card.getByText('Say what to print.'), card.getByText('Printed.')];
    const update = page.getByRole('button', { name: 'Update Printer' });
    const untold = { message: "It can't be told whether it was done.", nothing_changed: false };
    const unknown = [
        [(route: Route) => route.abort(), 'The connection was lost'],
        [(route: Route) => route.fulfill({ status: 504, json: untold }), untold.message],
    ] as const;
    for (const [typed, answer, other] of [['', wrong, right], ['<p>Once more</p>', right, wrong]] as const) {
        await says.fill(typed);
        await print.click();
        await expect(answer).toBeVisible();
        await says.pressSequentially(' and more');
        const since = await says.inputValue();

        // A form that is refused saves nothing, and what the button said is as true as before.
        await page.getByLabel('Your password').fill('not it');
        await update.click();
        await expect(page.getByText("That isn't your password.")).toBeVisible();
        await expect(answer).toBeVisible();

        // Nor is anything known of a save that wasn't answered, or that can't be told of.
        for (const [answers, says] of unknown) {
            await page.route('**/printers/*/edit', answers);
            await page.getByLabel('Your password').fill(PASSWORD);
            await update.click();
            await expect(page.locator('.lost')).toContainText(says);
            await expect(answer).toBeVisible();
            await page.unroute('**/printers/*/edit');
        }

        await page.getByLabel('Your password').fill(PASSWORD);
        await update.click();
        await expect(page.getByRole('status').filter({ hasText: 'Printer updated.' })).toBeVisible();
        await expect(answer).toHaveCount(0);
        await expect(other).toHaveCount(0);
        // What was typed into the card since stays, and it works as before.
        await expect(says).toHaveValue(since);
    }
    await print.click();
    await expect(right).toBeVisible();
});

test('what a button of a card said goes as well where somebody else saved the record first', async ({ page, browser, baseURL }) => {
    await signIn(page);
    const name = named('Both');
    await addPrinter(page, name);
    const other = await (await browser.newContext({ baseURL })).newPage();
    await signIn(other);
    await other.goto(page.url());
    await expect(other.getByLabel('Name')).toHaveValue(name);
    const card = page.getByRole('region', { name: 'Printer' });
    const [says, printed] = [card.getByLabel('What it says'), card.getByText('Printed.')];
    await card.getByRole('button', { name: 'Print', exact: true }).click();
    await expect(printed).toBeVisible();
    await says.fill('<p>The next one</p>');
    const save = async (of: Page, as: string) => {
        await of.getByLabel('Name').fill(as);
        await of.getByLabel('Your password').fill(PASSWORD);
        await of.getByRole('button', { name: 'Update Printer' }).click();
    };
    await save(other, `${name}, theirs`);
    await expect(other.getByRole('status')).toHaveText('Printer updated.');

    // The form is that of the printer as it is now, and what the button said was said of it as it was.
    await save(page, `${name}, mine`);
    await expect(page.getByRole('alert').filter({ hasText: 'Somebody else saved this printer' })).toContainText('What you typed is still here.');
    await expect(page.getByLabel('Name')).toHaveValue(`${name}, mine`);
    await expect(printed).toHaveCount(0);
    await expect(page.locator('.notice')).toHaveCount(1);
    await expect(says).toHaveValue('<p>The next one</p>');

    page.once('dialog', (dialog) => void dialog.accept());
    await save(page, `${name}, mine`);
    await expect(page.getByRole('status')).toHaveText('Printer updated.');
    await expect(page.locator('.notice')).toHaveCount(1);
    await expect(says).toHaveValue('<p>The next one</p>');

    // And where the printer is there no more, though its form is.
    await card.getByRole('button', { name: 'Print', exact: true }).click();
    await expect(printed).toBeVisible();
    other.on('dialog', (dialog) => void dialog.accept());
    await other.getByLabel('Your password').fill(PASSWORD);
    await other.getByRole('button', { name: 'Delete' }).click();
    await expect(other.getByRole('status')).toHaveText(/Printers deleted: 1/);
    await save(page, `${name}, once more`);
    await expect(page.locator('.lost').getByRole('alert')).toContainText("This printer isn't there any more, so nothing was saved.");
    await expect(printed).toHaveCount(0);
    await other.context().close();
});

test('what a typed password opened is not left standing, on the page or behind Back', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await print(page, '<p>For your eyes only</p>');
    const sent = page.getByRole('group', { name: 'The page as it was sent' });
    const asked: string[] = [];
    page.on('request', (request) => asked.push(new URL(request.url()).pathname));
    const job = new URL(page.url()).pathname;
    const dashboard = async () => {
        await page.getByRole('link', { name: 'Dashboard' }).first().click();
        await expect(page).toHaveURL('/admin');
        asked.length = 0;
    };

    // A step back asks the server whether it may still be shown, while the password counts and after. The clock goes
    // on without a timer, as it does while the machine sleeps.
    await dashboard();
    await page.goBack();
    await expect(sent).toBeVisible();
    expect(asked).toContain(job);
    await dashboard();
    await page.clock.setSystemTime(Date.now() + 16 * 60 * 1_000);
    await page.goBack();
    await expect(sent).toBeVisible();
    expect(asked).toContain(job);

    // And the page that was left open is loaded again by itself. The clock was wound on here and not at the server.
    asked.length = 0;
    await page.clock.fastForward('15:01');
    await expect.poll(() => asked).toContain(job);
    await expect(sent).toBeVisible();
});

/** Has the site give no page for an address, so that the browser stays where it is, and counts how often it is asked. */
async function silent(page: Page, address: string) {
    const count = { asked: 0 };
    await page.route(address, async (route) => {
        count.asked++;
        await route.fulfill({ status: 204 });
    });

    return count;
}

/** A page that shows what is only for whoever typed their password lately, on a clock of the test's. */
async function opened(page: Page) {
    await page.clock.install();
    await signIn(page);
    await print(page, '<p>For your eyes only</p>');

    return page.getByRole('group', { name: 'The page as it was sent' });
}

test('what a typed password opened goes when its time is over, whether or not the server answers', async ({ page }) => {
    const sent = await opened(page);
    const count = await silent(page, '**/admin/print-jobs/*/card');
    await page.clock.fastForward('15:01');
    await expect.poll(() => count.asked).toBe(1);
    // Nothing is left to look for, and Playwright waits for a page that doesn't come before it looks.
    expect(await page.evaluate(() => document.body.childNodes.length)).toBe(0);
});

test('whoever sets the clock back has no more time for it', async ({ page }) => {
    const sent = await opened(page);
    const count = await silent(page, '**/admin/print-jobs/*/card');
    await page.clock.setSystemTime(Date.now() - 60 * 60 * 1_000);
    await page.clock.fastForward('14:00');
    await expect(sent).toBeVisible();
    await page.clock.fastForward('01:01');
    await expect.poll(() => count.asked).toBe(1);
    expect(await page.evaluate(() => document.body.childNodes.length)).toBe(0);
});

test('a browser that has no room forgets it all the same, and so does a page that it kept whole', async ({ page }) => {
    await page.addInitScript(() => {
        const { setItem } = Storage.prototype;
        // What Inertia itself keeps has to be there: it shows no page without it.
        Storage.prototype.setItem = function (key: string, value: string) {
            if (key.startsWith('admin-')) throw new DOMException('There is no room.', 'QuotaExceededError');
            setItem.call(this, key, value);
        };
    });
    const sent = await opened(page);
    let count = await silent(page, '**/admin/print-jobs/*/card');
    await page.clock.fastForward('14:50');
    await expect(sent).toBeVisible();
    await page.clock.fastForward('00:20');
    await expect.poll(() => count.asked).toBe(1);
    expect(await page.evaluate(() => document.body.childNodes.length)).toBe(0);

    await page.unroute('**/admin/print-jobs/*/card');
    await page.reload();
    await expect(sent).toBeVisible();
    count = await silent(page, '**/admin/print-jobs/*/card');
    // Playwright starts its browsers without this, so the page is told what they would tell it.
    await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true })));
    await expect.poll(() => count.asked).toBe(1);
    expect(await page.evaluate(() => document.body.childNodes.length)).toBe(0);
});

test('signing out in one tab ends what a typed password opened in the others', async ({ page, context }) => {
    const sent = await opened(page);
    // One tab stands on the page, and one has it behind Back.
    const left = await context.newPage();
    await left.goto(page.url());
    await expect(left.getByRole('group', { name: 'The page as it was sent' })).toBeVisible();
    await left.getByRole('link', { name: 'Dashboard' }).first().click();
    await expect(left).toHaveURL('/admin');
    const other = await context.newPage();
    await other.goto('/admin');
    await other.getByRole('button', { name: /Howdy/ }).click();
    await other.getByRole('button', { name: 'Log Out' }).click();
    await expect(other).toHaveURL('/admin/login');
    await expect(page).toHaveURL('/admin/login');
    await expect(sent).toHaveCount(0);
    await left.goBack();
    await expect(left).toHaveURL('/admin/login');
    await expect(left.getByText('your eyes')).toHaveCount(0);
});

/** Adds a printer with a PIN, which its page shows to whoever typed their password lately. */
async function addWithPin(page: Page, name: string) {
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
}

test('a question that stands open when the time is over goes with the page', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Safe'));
    const count = await silent(page, '**/admin/printers/*/edit');
    await page.getByRole('button', { name: 'Delete' }).click();
    await expect(page.getByRole('dialog', { name: 'Delete' })).toBeVisible();
    await page.clock.fastForward('15:01');
    await expect.poll(() => count.asked).toBe(1);
    expect(await page.evaluate(() => document.body.childNodes.length)).toBe(0);
});

test('the words in a form stay when what a card under it showed is over', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Vault'));
    const card = page.getByRole('region', { name: 'Printer' });
    const address = page.getByLabel('Address');

    // The server takes its time: the PIN is gone at once, and what was typed stands.
    await address.fill('10.0.0.77');
    const held: (() => Promise<void>)[] = [];
    await page.route('**/admin/printers/*/edit', (route) => void held.push(() => route.continue()));
    await page.clock.fastForward('15:01');
    await expect.poll(() => held.length).toBe(1);
    await expect(page.getByText('4711')).toHaveCount(0);
    await expect(address).toHaveValue('10.0.0.77');
    // Then the card is there again, as the server has it now, and the words still are.
    await held.pop()!();
    await expect(card.getByRole('heading', { name: 'The PIN' })).toBeVisible();
    await expect(address).toHaveValue('10.0.0.77');

});

test('words typed into a form or a card stay, whatever the server answers when the time is over', async ({ page, context }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Loft'));
    const card = page.getByRole('region', { name: 'Printer' });
    const address = page.getByLabel('Address');
    const text = card.getByLabel('What it says');
    await address.fill('10.0.0.77');
    await text.fill('Half a page');

    // An error page of the admin's own is no reason to lose them, and shows no PIN either.
    let answers = 0;
    await page.route('**/admin/printers/*/edit', async (route) => {
        const answer = await route.fetch();
        const said = await answer.json();
        await route.fulfill({ response: answer, json: { ...said, component: 'Error', props: { ...said.props, error: { status: 429, message: '' } } } });
        answers++;
    });
    await page.clock.fastForward('15:01');
    await expect.poll(() => answers).toBe(1);
    await expect(page.getByText('4711')).toHaveCount(0);
    await expect(address).toHaveValue('10.0.0.77');
    await page.unroute('**/admin/printers/*/edit');

    // Nor is somebody else who saved the same record.
    await page.reload();
    await expect(card.getByText('4711')).toBeVisible();
    await address.fill('10.0.0.78');
    await text.fill('Another half');
    const other = await context.newPage();
    await other.goto(page.url());
    await other.getByLabel('Address').fill('10.0.0.5');
    await other.getByLabel('Your password').fill(PASSWORD);
    await other.getByRole('button', { name: 'Update' }).click();
    await expect(other.getByText('Printer updated.')).toBeVisible();
    await other.close();
    // The password was typed again meanwhile, so the server shows the PIN again: the page asks for no more than its card.
    await page.route('**/admin/printers/*/edit', async (route) => {
        const answer = await route.fetch();
        const said = (await answer.text()).replaceAll('4711', 'gone').replace(/"typed":\d+,?/, '');
        await route.fulfill({ response: answer, body: said });
    });
    await page.clock.fastForward('15:01');
    await expect(card.getByText('gone')).toBeVisible();
    await expect(page.getByText('4711')).toHaveCount(0);
    await expect(address).toHaveValue('10.0.0.78');
    await expect(text).toHaveValue('Another half');
});

test('words typed into a card on a page of its own stay, too, in a browser without channels', async ({ page }) => {
    await page.addInitScript(() => {
        window.BroadcastChannel = class {
            constructor() {
                throw new DOMException('Not here.', 'SecurityError');
            }
        } as never;
    });
    const sent = await opened(page);
    // The example's card has a field on its form alone.
    const field = { part: 'field', value: '', field: { key: 'note', label: 'Note', type: 'text', required: false, disabled: false, help: null, options: [] } };
    await page.route('**/admin/print-jobs/*/card', async (route) => {
        const answer = await route.fetch();
        if (route.request().isNavigationRequest()) {
            return route.fulfill({ response: answer, body: (await answer.text()).replace('"parts":[', `"parts":[${JSON.stringify(field)},`) });
        }
        const said = await answer.json();
        said.props.options.sections[0].card.parts = [field, { part: 'text', text: 'No more than this' }];
        delete said.props.typed;
        await route.fulfill({ response: answer, json: said });
    });
    await page.reload();
    await expect(sent).toBeVisible();
    await page.getByRole('textbox', { name: 'Note' }).fill('Half a note');
    await page.clock.fastForward('15:01');
    await expect(page.getByText('No more than this')).toBeVisible();
    await expect(sent).toHaveCount(0);
    await expect(page.getByRole('textbox', { name: 'Note' })).toHaveValue('Half a note');
});

test('what a card shows more after a press ends in time, too', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Attic'));
    // The page is there from before the password was typed: it has no PIN, and heard of no time.
    await withoutPin(page);
    const card = page.getByRole('region', { name: 'Printer' });
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByText('4711')).toBeVisible();
    const count = await silent(page, '**/admin/printers/*/edit');
    await page.clock.fastForward('15:01');
    await expect.poll(() => count.asked).toBe(1);
    expect(await page.evaluate(() => document.body.childNodes.length)).toBe(0);
});

/** Signs out in a tab of its own. */
async function signOutElsewhere(context: BrowserContext) {
    const other = await context.newPage();
    await other.goto('/admin');
    await other.getByRole('button', { name: /Howdy/ }).click();
    await other.getByRole('button', { name: 'Log Out' }).click();
    await expect(other).toHaveURL('/admin/login');

    return other;
}

/** The form of a printer as it is shown to somebody who typed their password too long ago: without its PIN. */
async function withoutPin(page: Page) {
    await page.route('**/admin/printers/*/edit', async (route) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: (await answer.text()).replaceAll('4711', '****').replace(/"typed":\d+,?/, '') });
    });
    await page.reload();
    await expect(page.getByRole('region', { name: 'Printer' }).getByText('****')).toBeVisible();
}

test('a press that is answered after a sign-out in another tab opens nothing', async ({ page, context }) => {
    await signIn(page);
    await addWithPin(page, named('Gate'));
    await withoutPin(page);
    const card = page.getByRole('region', { name: 'Printer' });
    let arrives: () => void = () => {};
    const out = new Promise<void>((resolve) => (arrives = resolve));
    let isPressed = false;
    await page.route('**/admin/printers/*/card', async (route) => {
        const answer = await route.fetch();
        isPressed = true;
        await out;
        await route.fulfill({ response: answer });
    });
    await card.getByRole('button', { name: 'Print' }).click();
    await expect.poll(() => isPressed).toBe(true);
    await signOutElsewhere(context);
    await page.unroute('**/admin/printers/*/edit');
    arrives();
    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByText('4711')).toHaveCount(0);
});

test('a sign-out in another tab takes a form with words in it as well', async ({ page, context }) => {
    await signIn(page);
    const name = named('Porch');
    await addWithPin(page, name);
    const edit = page.url();
    await page.getByLabel('Address').fill('10.0.0.77');
    const other = await signOutElsewhere(context);
    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByLabel(/^Address/)).toHaveCount(0);

    // Somebody else has signed in by the time it asks. The words aren't theirs.
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    // Both tabs asked without a session at one moment, and the session that is kept may be the other one's, which
    // doesn't know where this tab was.
    await expect(page).not.toHaveURL('/admin/login');
    await page.goto(edit);
    await page.getByLabel('Address').fill('10.0.0.78');
    await page.route('**/admin/printers/*/edit', async (route) => {
        const answer = await route.fetch();
        if (route.request().isNavigationRequest()) return route.fulfill({ response: answer });
        const said = await answer.json();
        await route.fulfill({ response: answer, json: { ...said, props: { ...said.props, admin: { ...said.props.admin, user: { name: 'Somebody else' } } } } });
    });
    const loaded = page.waitForRequest((request) => request.isNavigationRequest() && request.url() === edit);
    await other.route('**/admin/logout', (route) => route.abort());
    await other.goto('/admin');
    await other.getByRole('button', { name: /Howdy/ }).click();
    await other.getByRole('button', { name: 'Log Out' }).click();
    await loaded;
    await expect(page.getByLabel('Address')).toHaveValue('10.0.0.9');
});

test('a sign-out from the page that lets nobody in is heard in the other tabs too, answered or not', async ({ page, context }) => {
    await signIn(page);
    await addWithPin(page, named('Lodge'));
    const edit = page.url();
    const other = await context.newPage();
    await other.goto('/admin');
    // The page somebody has who may not enter the admin any more, but for its status: the test needs the session.
    await other.route('**/admin/printers', async (route) => {
        const answer = await route.fetch();
        const said = await answer.json();
        const props = { ...said.props, admin: { ...said.props.admin, user: null }, error: { status: 403, message: 'Forbidden' } };
        await route.fulfill({ response: answer, json: { ...said, component: 'Error', props } });
    });
    await other.getByRole('link', { name: 'Printers', exact: true }).first().click();
    await other.route('**/admin/logout', (route) => route.abort());
    const asksAgain = page.waitForRequest((request) => request.isNavigationRequest() && request.url() === edit);
    await other.getByRole('button', { name: 'log out' }).click();
    await asksAgain;
});

test('what a press opened ends in time, also after the form was sent and refused', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Shed'));
    await withoutPin(page);
    const card = page.getByRole('region', { name: 'Printer' });
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByText('4711')).toBeVisible();
    await page.getByLabel('Address').fill('10.0.0.77');
    await page.getByLabel('Your password').fill('not it');
    await page.getByRole('button', { name: 'Update' }).click();
    await expect(page.getByText("That isn't your password.")).toBeVisible();
    await expect(card.getByText('4711')).toBeVisible();
    await page.clock.fastForward('15:01');
    await expect(page.getByText('4711')).toHaveCount(0);
    await expect(card.getByText('****')).toBeVisible();
    // What was typed is there still: a refused form has it too.
    await expect(page.getByLabel('Address')).toHaveValue('10.0.0.77');
});

test('what a press opened marks no page but that one', async ({ page }) => {
    await signIn(page);
    await addWithPin(page, named('Gable'));
    await withoutPin(page);
    const card = page.getByRole('region', { name: 'Printer' });
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByText('4711')).toBeVisible();
    const marked = page.locator('html[data-shows-more]');
    await expect(marked).toHaveCount(1);
    // The profile is a form as well, for another record.
    await page.getByRole('button', { name: /^Howdy/ }).click();
    await page.getByRole('link', { name: 'Edit Profile' }).click();
    await expect(page.getByRole('heading', { name: 'Profile', level: 1 })).toBeVisible();
    await expect(marked).toHaveCount(0);
});

test('whoever is sent elsewhere when the time is over leaves no form behind, and neither does a screen that is another now', async ({ page }) => {
    await signIn(page);
    await addWithPin(page, named('Porch'));
    // By the browser's own clock: one that is set forward in a page is set forward in the page it loads as well.
    const soon = async (route: Route, more: (said: string) => string) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: more(await answer.text()).replace(/"typed":\d+/, '"typed":4') });
    };
    let loads = 0;
    // An application's own page to sign in, to which its own guard sends people.
    await page.route('**/admin/printers/*/edit', (route) => {
        // Whoever is signed in is sent on from there.
        if (!route.request().isNavigationRequest()) return route.continue({ url: new URL('/admin/login', page.url()).href });

        return loads++ ? route.continue() : soon(route, (said) => said);
    });
    const address = page.getByLabel('Address');
    await page.reload();
    await address.fill('10.0.0.77');
    await expect.poll(() => loads, { timeout: 15_000 }).toBe(2);
    await expect(address).toHaveValue('10.0.0.9');

    // All of a settings screen is one form. What was typed into the one before may belong to nothing in this.
    let version = 1;
    let asks = 0;
    await page.route('**/admin/settings/reminders', (route) => {
        if (route.request().isNavigationRequest()) loads++;
        else asks++;

        return soon(route, (said) => said.replace('"options":{', `"typed":0,"options":{"version":${version},`));
    });
    const field = page.locator('.form-table').getByRole('spinbutton').or(page.locator('.form-table').getByRole('textbox')).first();
    loads = 0;
    await page.goto('/admin/settings/reminders');
    const was = await field.inputValue();
    await field.fill('5');
    await expect.poll(() => asks, { timeout: 15_000 }).toBeGreaterThan(0);
    await expect(field).toHaveValue('5');
    expect(loads).toBe(1);
    version = 2;
    await expect.poll(() => loads, { timeout: 15_000 }).toBe(2);
    await expect(field).toHaveValue(was);
});

test('a press on its way when the time is over is told of', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Stair'));
    const card = page.getByRole('region', { name: 'Printer' });
    const text = card.getByLabel('What it says');
    let held: (() => Promise<void>)[] = [];
    await page.route('**/admin/printers/*/card', async (route) => {
        const answer = await route.fetch();
        held.push(() => route.fulfill({ response: answer }));
    });
    // With words in the card it is drawn again, and without any the page is loaded again.
    for (const words of ['Half a page', '']) {
        held = [];
        if (words) await text.fill(words);
        else await text.evaluate((box: HTMLTextAreaElement) => void (box.value = 'Printed'));
        await page.clock.fastForward('14:50');
        await card.getByRole('button', { name: 'Print' }).click();
        await expect.poll(() => held.length).toBe(1);
        await page.clock.fastForward('00:15');
        // The page is empty until the press is answered, and one with words in it stands.
        expect(await page.evaluate(() => document.body.childNodes.length > 0)).toBe(words !== '');
        await held.pop()!();
        await expect(card.getByText('What you pressed was done')).toBeVisible();
        await page.reload();
        await expect(card.getByText('4711')).toBeVisible();
        await expect(card.getByText('What you pressed was done')).toHaveCount(0);
    }
});

test('a page that is drawn again and shows more again ends a second time', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Well'));
    const card = page.getByRole('region', { name: 'Printer' });
    // The password was typed again in another tab meanwhile, as far as this one can tell: the server shows the PIN.
    await page.getByLabel('Address').fill('10.0.0.77');
    let asked = 0;
    page.on('request', (request) => void (request.url().endsWith('/edit') && asked++));
    await page.clock.fastForward('15:01');
    await expect.poll(() => asked).toBe(1);
    await expect(card.getByText('4711')).toBeVisible();
    await page.route('**/admin/printers/*/edit', (route) => route.abort());
    await page.clock.fastForward('15:01');
    await expect.poll(() => asked).toBe(2);
    await expect(page.getByText('4711')).toHaveCount(0);
    await expect(page.getByLabel('Address')).toHaveValue('10.0.0.77');
});

test('whoever types into a card when the time is over goes on typing', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Nook'));
    const card = page.getByRole('region', { name: 'Printer' });
    const text = card.getByLabel('What it says');
    const held: (() => Promise<void>)[] = [];
    await page.route('**/admin/printers/*/edit', (route) => void held.push(() => route.continue()));
    await text.fill('');
    await page.keyboard.type('Half');
    await page.clock.fastForward('15:01');
    await expect.poll(() => held.length).toBe(1);
    await expect(page.getByText('4711')).toHaveCount(0);
    await page.keyboard.type(' a page');
    await held.pop()!();
    await expect(card.getByRole('heading', { name: 'The PIN' })).toBeVisible();
    await page.keyboard.type(' and more');
    await expect(text).toHaveValue('Half a page and more');
});

test('Enter held too long, or anything pressed twice, deletes nothing', async ({ page }) => {
    await signIn(page);
    await addWithPin(page, named('Cellar'));
    let deletions = 0;
    page.on('request', (request) => void (request.url().endsWith('/bulk') && deletions++));
    const asked = page.getByRole('dialog', { name: 'Delete' });
    await page.getByLabel('Your password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Delete' }).focus();
    await page.keyboard.down('Enter');
    for (let more = 0; more < 5; more++) await page.keyboard.down('Enter');
    await page.keyboard.up('Enter');
    // Held on, it asks again and answers No again. It never says OK.
    if (await asked.isVisible()) await page.keyboard.press('Escape');
    await expect(asked).toHaveCount(0);
    await page.keyboard.press('Enter');
    await page.keyboard.press('Enter');
    await expect(asked).toHaveCount(0);
    expect(deletions).toBe(0);
    // Nor does a double click whose second half comes down on the answer. The clock stands still for it.
    const ok = asked.getByRole('button', { name: 'OK' });
    await page.clock.install();
    await page.clock.pauseAt(Date.now() + 60_000);
    await page.getByRole('button', { name: 'Delete' }).click();
    const { x, y, width, height } = (await ok.boundingBox())!;
    await page.mouse.click(x + width / 2, y + height / 2);
    await expect(asked).toBeVisible();
    expect(deletions).toBe(0);
    await page.clock.runFor(600);
    await ok.click();
    await expect.poll(() => deletions).toBe(1);
});

test('a sign-out is heard without storage and by a page on its way, and one that failed costs no words', async ({ page, context }) => {
    await context.addInitScript(() => {
        const { setItem } = Storage.prototype;
        Storage.prototype.setItem = function (key: string, value: string) {
            if (key.startsWith('admin-')) throw new DOMException('There is no room.', 'QuotaExceededError');
            setItem.call(this, key, value);
        };
    });
    await signIn(page);
    await addWithPin(page, named('Yard'));
    const address = page.getByLabel('Address');
    const card = page.getByRole('region', { name: 'Printer' });
    await address.fill('10.0.0.77');
    const other = await context.newPage();
    await other.goto('/admin');
    const leave = async () => {
        await other.getByRole('button', { name: /Howdy/ }).click();
        await other.getByRole('button', { name: 'Log Out' }).click();
    };

    await other.route('**/admin/logout', (route) => route.abort());
    const asked = page.waitForRequest(/\/edit$/);
    await leave();
    await asked;
    await expect(card.getByText('4711')).toBeVisible();
    await expect(address).toHaveValue('10.0.0.77');
    await other.unroute('**/admin/logout');

    // This one is asked for before the sign-out and answered after it.
    await page.goto('/admin/printers');
    let arrives: () => void = () => {};
    const out = new Promise<void>((resolve) => (arrives = resolve));
    let asks = 0;
    await page.route('**/edit', async (route) => {
        const answer = await route.fetch();
        if (++asks === 1) await out;
        await route.fulfill({ response: answer });
    });
    await page.goto('/admin/printers?paged=99', { waitUntil: 'load' });
    await page.getByRole('link', { name: /^Edit Yard/ }).last().click({ noWaitAfter: true });
    await expect.poll(() => asks).toBe(1);
    await other.goto('/admin');
    await leave();
    await expect(other).toHaveURL('/admin/login');
    arrives();
    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByText('4711')).toHaveCount(0);
});

/** Has the page of a printed job say `letter()` in place of LETTER, and `name()` in place of its printer's name. */
async function says(page: Page, letter: () => string, name?: () => string) {
    // Longer than what can be typed on the card it is printed from.
    await page.route(/\/admin\/print-jobs\/\d+\/card$/, async (route) => {
        const answer = await route.fetch();
        const within = (text: string) => JSON.stringify(text).slice(1, -1);
        const body = (await answer.text()).replaceAll('LETTER', () => within(letter()));
        await route.fulfill({ response: answer, body: name ? body.replace(/Odd \d+/g, () => within(name())) : body });
    });
    await print(page, 'LETTER');
}

test('a text of any letters is drawn in seconds, and an ordinary one as it is', async ({ page }) => {
    test.setTimeout(240_000);
    await signIn(page);
    let letter = '';
    await says(page, () => letter);
    const sent = page.getByRole('group', { name: 'The page as it was sent' });
    const more = sent.getByRole('button', { name: 'Show more' });
    const again = async (one: string) => {
        letter = one;
        await page.reload();
    };

    for (const one of [
        '今天的会议改到下午三点。'.repeat(200),
        'שלום Ada, הזמנה 1234 (שני פריטים) נשלחה ב-12.5. Your order (2 items) is on its way.\n'.repeat(33),
        'a'.repeat(2_900),
    ]) {
        await again(one);
        await expect(sent).toHaveText(one);
        await expect(sent.locator('*')).toHaveCount(0);
    }

    for (const [nth, one] of [
        // Words of some thousand letters, for one browser or another.
        'a\ufe0f',
        '\u0628\u064e',
        '漢\ufe0f',
        'a\ufe0f\ufeff',
        '々\ufe0f',
        // Words both ways.
        '\u202ea\u202c',
        '\u05e9 ,a ,1 .',
        '\u05e9( a a ',
        '\u05e9[a\u05e9(1] a ',
        '\u2067a( \u2069',
        '\u05e9a',
        '\u2067a\u2066\u05e9',
        // Letters that no font has, a few of them again and again.
        '\ud83c\uddea\u0640',
        '\u2028(\u20e3\u00a0\u094d',
        '\u1039a.',
        '\u0660+',
        '\u2068"\ud83c\udffd',
    ].entries()) {
        const begun = Date.now();
        await again(one.repeat(Math.ceil(100_000 / one.length)));
        await expect(more).toBeVisible({ timeout: 20_000 });
        await more.click();
        await expect(sent.locator('.panel-piece')).toHaveCount(2);
        expect(Date.now() - begun, `letter ${nth}`).toBeLessThan(8_000);
    }

    // And as many different ones.
    let different = '';
    for (let code = 0x4e00; code < 0x4e00 + 7_000; code++) different += String.fromCharCode(code);
    await again(different);
    await expect(sent.locator('.panel-piece')).toHaveText(new RegExp(`^${different.slice(0, 2_900)}`));
});

test('a long text is shown piece by piece, and nothing of it is lost', async ({ page }) => {
    await signIn(page);
    let letter = '';
    await says(page, () => letter);
    const sent = page.getByRole('group', { name: 'The page as it was sent' });
    const pieces = sent.locator('.panel-piece');
    const more = sent.getByRole('button', { name: 'Show more' });
    const all = async () => (await pieces.allTextContents()).join('');

    // It ends behind a line, behind a word, and never between the two halves of a letter. The name of the printer is on the
    // card as well, and counts.
    for (const [one, ends] of [
        [`${'word '.repeat(500)}\n${'more '.repeat(900)}`, /^(word ){500}\n$/],
        ['words '.repeat(1_200), /^(words ){480,500}$/],
        [`a${'\ud83d\ude00'.repeat(3_500)}`, /^a(\ud83d\ude00){1450,1499}$/],
        [`${'\ud83d\ude00'.repeat(3_500)}`, /^(\ud83d\ude00){1450,1500}$/],
        ['a'.repeat(7_000), /^a{2900,3000}$/],
    ] as const) {
        letter = one;
        await page.reload();
        await expect(pieces).toHaveCount(1);
        expect(await all()).toMatch(ends);
        await more.focus();
        await page.keyboard.press('Enter');
        await expect(pieces).toHaveCount(2);
        await expect(more).toBeFocused();
        // On a line of its own: within the first one's last line, the browser would lay out both again, and in the end all.
        const [first, second] = await pieces.evaluateAll((all) => all.map((one) => one.getClientRects()[0]!));
        expect(second!.left).toBe(first!.left);
        expect(second!.top - first!.bottom).toBeGreaterThan(-1);
        await page.keyboard.press('Enter');
        await expect(more).toHaveCount(0);
        expect(await all()).toBe(one);
        // Whoever reads with the keyboard goes on where they were.
        await expect(pieces.last()).toBeFocused();
    }
});

test('all that a card says is counted together, and nothing on it is left out', async ({ page }) => {
    await signIn(page);
    let name = '';
    await says(
        page,
        () => 'The page. '.repeat(100),
        () => name,
    );
    const sent = page.getByRole('group', { name: 'The page as it was sent' });
    await expect(sent).toHaveText('The page. '.repeat(100));
    // A sender's name is on it before anybody presses anything.
    name = 'x'.repeat(5_000);
    await page.reload();
    const card = page.locator('.panel-section');
    await expect(card.locator('.panel-piece').first()).toHaveText('x'.repeat(3_000));
    await expect(sent.locator('.panel-piece')).toHaveText('The page. '.repeat(20));
    await expect(card.getByRole('button', { name: 'Show more' })).toHaveCount(2);
    await sent.getByRole('button', { name: 'Show more' }).click();
    await expect(sent).toHaveText('The page. '.repeat(100));
});

test('the answer to a press says why, whatever stands in the card', async ({ page }) => {
    await signIn(page);
    await addPrinter(page, named('Odd letters'));
    let different = '';
    for (let code = 0x4e00; code < 0x4e00 + 2_990; code++) different += String.fromCharCode(code);
    await page.route('**/admin/printers/*/edit', async (route) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: (await answer.text()).replace('"parts":[', `"parts":[${JSON.stringify({ part: 'text', text: different })},`) });
    });
    const why = 'The service is away (HTTP 503), and QUXZ: try it in five minutes, or $%&#;_^~|<> {again}.';
    await page.route('**/admin/printers/*/card', (route) => route.fulfill({ status: 422, json: { errors: { _form: why } } }));
    await page.reload();
    const card = page.getByRole('region', { name: 'Printer' });
    await expect(card.getByText(different.slice(0, 50))).toBeVisible();
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByText(why)).toBeVisible();
});

test('a question that a card asks does nothing once the card was drawn again', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await addWithPin(page, named('Ask'));
    await page.route('**/admin/printers/*/edit', async (route) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: (await answer.text()).replaceAll('"label":"Print"', '"label":"Print","confirm":"Print it now?"') });
    });
    let pressed = 0;
    page.on('request', (request) => void (request.url().endsWith('/card') && pressed++));
    await page.reload();
    const card = page.getByRole('region', { name: 'Printer' });
    await card.getByLabel('What it says').fill('Half a page');
    await card.getByRole('button', { name: 'Print' }).click();
    const sure = page.getByRole('dialog', { name: 'Print it now?' });
    await expect(sure).toBeVisible();
    await page.clock.fastForward('15:01');
    await expect(card.getByLabel('What it says')).toHaveValue('Half a page');
    await sure.getByRole('button', { name: 'OK' }).click();
    await expect(card.getByText("What you pressed wasn't done")).toBeVisible();
    expect(pressed).toBe(0);
});
