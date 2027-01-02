import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/**
 * Pages of a package's own in the admin's frame: the example's stationery cupboard, which the admin draws from a card,
 * and its floor plan, which has HTML, a stylesheet and a script of its own.
 */

async function signIn(page: Page, email: string) {
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page).toHaveURL('/admin');
}

/** Everything a script failed at, and nothing the page's policy refused: the floor plan has two such things on purpose. */
function errors(page: Page): string[] {
    const heard: string[] = [];
    page.on('pageerror', (error) => heard.push(String(error)));

    return heard;
}

/** The scripts fetched since. */
function scripts(page: Page): string[] {
    const fetched: string[] = [];
    page.on('request', (request) => {
        const { pathname } = new URL(request.url());
        if (pathname.endsWith('.js')) fetched.push(pathname);
    });

    return fetched;
}

const current = (page: Page) => page.locator('#adminmenu [aria-current="page"]');

test('a page that a card draws: its place in the frame, its buttons, and the address it was opened at', async ({
    page,
}) => {
    const heard = errors(page);
    const fetched = scripts(page);
    await signIn(page, 'admin@example.test');
    await page.locator('#adminmenu').getByRole('link', { name: 'Cupboard' }).click();
    await expect(page).toHaveURL('/admin/cupboard');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('What is left in the cupboard');
    await expect(page).toHaveTitle(/^What is left in the cupboard · /);
    await expect(current(page)).toHaveText('Cupboard');
    const pens = page.locator('tr', { hasText: 'pens' });
    await expect(pens).toBeVisible();
    // What draws it is the file that a section, a settings screen and a box on the Dashboard are drawn by: the browser
    // has it from there, or fetches it now, and once.
    const files = fetched.map((path) => path.split('/').pop());
    expect(files.filter((name) => name === 'panels.js')).toHaveLength(1);
    expect(files).not.toContain('frame.js');

    // A wrong number is said at its field, and what was typed stays.
    const many = page.getByLabel('How many of each');
    await many.fill('0');
    await page.getByRole('button', { name: 'Fill it up' }).click();
    await expect(page.locator('#wpbody-content').getByRole('alert')).toHaveText('A number from 1 to 99.');
    await expect(many).toHaveValue('0');
    await many.fill('2');
    await many.press('Enter');
    await expect(page.getByRole('status')).toContainText('The cupboard is full.');
    await expect(pens).toContainText('2');

    // Under an address with a question in it the page is asked that again after each button.
    await page.goto('/admin/cupboard?only=pens');
    await expect(pens).toBeVisible();
    await expect(page.locator('tr', { hasText: 'envelopes' })).toHaveCount(0);
    await expect(current(page)).toHaveText('Cupboard');
    for (const left of ['1', '0']) {
        await pens.getByRole('button', { name: 'Take one' }).click();
        await expect(page.getByRole('status')).toContainText('Taken.');
        await expect(pens).toContainText(left);
        await expect(page.locator('tr', { hasText: 'envelopes' })).toHaveCount(0);
    }
    await expect(pens.getByRole('button')).toHaveCount(0);

    // Someone who may only take isn't offered to fill it, and someone without either has no such page.
    await page.context().clearCookies();
    await signIn(page, 'cara@example.test');
    await page.goto('/admin/cupboard');
    await expect(page.locator('tr', { hasText: 'envelopes' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Fill it up' })).toHaveCount(0);
    await expect(page.locator('#adminmenu').getByRole('link', { name: 'Floor plan' })).toHaveCount(0);
    expect((await page.goto('/admin/floor-plan'))?.status()).toBe(403);
    expect(heard).toEqual([]);
});

test('a page with HTML of its own: its styles, its script, its form and its place in the menu', async ({
    page,
    browserName,
}) => {
    const heard = errors(page);
    await signIn(page, 'admin@example.test');
    const spacing = () =>
        page.getByRole('heading', { level: 1 }).evaluate((heading) => getComputedStyle(heading).letterSpacing);
    const fetched = scripts(page);
    await page.locator('#adminmenu').getByRole('link', { name: 'Floor plan' }).click();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 1');
    await expect(page).toHaveTitle(/^Floor 1 · /);
    await expect(current(page)).toHaveText('Floor plan');
    const desks = page.locator('.floor-desks li');
    await expect(desks).toHaveCount(6);
    // Its stylesheet counts, and its script has run, by the time it is seen.
    await expect(page.locator('.floor-desks')).toHaveCSS('display', 'grid');
    expect(await spacing()).toBe('1px');
    await expect(page.locator('body')).toHaveClass(/has-floor-plan/);
    expect(fetched.map((path) => path.split('/').pop())).toEqual(['frame.js', 'plan.js']);

    // A name from outside is text, whatever is in it. What the page's own HTML tries to run, the policy refuses.
    const name = 'Bo <b onclick="steal()">Berg</b>';
    await expect(desks.nth(1)).toContainText(name);
    await expect(page.locator('.floor-desks b')).toHaveCount(0);
    await desks.nth(1).getByRole('button').click();
    await expect(page.locator('.floor-said')).toHaveText(`${name} sits there.`);
    await expect(page).toHaveTitle(/^Floor 1 · /);

    // An address below the page's: the same item is the one that is marked. The visit loads no new document.
    await page.evaluate(() => ((window as unknown as { was: boolean }).was = true));
    await page.getByRole('link', { name: 'Floor 2' }).click();
    await expect(page).toHaveURL('/admin/floor-plan/2');
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 2');
    await expect(page).toHaveTitle(/^Floor 2 · /);
    await expect(current(page)).toHaveText('Floor plan');
    await expect(desks.nth(0)).toHaveText('Desk 1 Free');
    expect(await page.evaluate(() => (window as unknown as { was?: boolean }).was)).toBe(true);
    await desks.nth(0).getByRole('button').click();
    await expect(page.locator('.floor-said')).toHaveText('Nobody sits there.');

    // Its form posts as any form does: what is wrong is said, and so is what was done.
    await page.getByLabel('Name', { exact: true }).fill('');
    await page.getByRole('button', { name: 'Give them this desk' }).click();
    await expect(page.locator('.field-error')).toBeVisible();
    await page.getByLabel('Name', { exact: true }).fill(`Zoë <i> ${browserName}`);
    await page.getByLabel('Desk', { exact: true }).fill('3');
    await page.getByRole('button', { name: 'Give them this desk' }).click();
    await expect(page.locator('.notice')).toContainText(`Zoë <i> ${browserName} has desk 3.`);
    await expect(page).toHaveURL('/admin/floor-plan/2');
    await expect(desks.nth(2)).toContainText(`Zoë <i> ${browserName}`);

    // It leaves nothing behind on the page that comes after it, and is whole again on the way back.
    await page.locator('#adminmenu').getByRole('link', { name: 'Cupboard' }).click();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('What is left in the cupboard');
    await expect(page.locator('tr', { hasText: 'pens' })).toBeVisible();
    await expect(page.locator('body')).not.toHaveClass(/has-floor-plan/);
    expect(await spacing()).not.toBe('1px');
    await expect(page.locator('link[href*="plan.css"]')).toHaveCount(0);
    await page.goBack();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 2');
    await expect(desks).toHaveCount(6);
    await expect(page.locator('body')).toHaveClass(/has-floor-plan/);
    await expect(page.locator('link[href*="plan.css"]')).toHaveCount(1);
    expect(heard).toEqual([]);
});

test('a script of such a page has the password typed where the page stands', async ({ page, context, browserName }) => {
    const heard = errors(page);
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByLabel('Remember Me').check();
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page).toHaveURL('/admin');
    // The browser comes back another day, to a session that never typed the password.
    const remembered = (await context.cookies()).filter((cookie) => cookie.name.startsWith('remember_'));
    expect(remembered).toHaveLength(1);
    await context.clearCookies();
    await context.addCookies(remembered);

    await page.goto('/admin/floor-plan/2');
    const desk = page.locator('.floor-desks li').nth(3);
    const name = page.getByLabel('Name', { exact: true });
    await name.fill(`Nils ${browserName}`);
    await page.getByLabel('Desk', { exact: true }).fill('4');
    await page.getByRole('button', { name: 'Give them this desk' }).click();
    await expect(desk).toContainText(`Nils ${browserName}`);

    // It takes more than an open session, and asks on the page. What is half typed there stays, whatever is answered.
    await name.fill('Half a na');
    const posted: string[] = [];
    page.on('request', (request) => {
        if (request.method() === 'POST') posted.push(new URL(request.url()).pathname);
    });
    const clear = page.getByRole('button', { name: 'Clear the floor' });
    const asks = page.getByRole('dialog', { name: 'Type your password to clear the floor.' });
    const field = asks.getByLabel('Your password');
    const said = page.locator('.floor-said');
    await clear.click();
    await expect(field).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(asks).toHaveCount(0);
    await expect(said).toHaveText('Nothing was changed.');
    await expect(desk).toContainText(`Nils ${browserName}`);

    await clear.click();
    await field.fill('not it');
    await asks.getByRole('button', { name: 'Continue' }).click();
    await expect(asks.getByRole('alert')).toHaveText("That isn't your password.");
    await expect(field).toHaveValue('');
    await field.fill(PASSWORD);
    await field.press('Enter');
    await expect(said).toHaveText('The floor is empty.');
    await expect(asks).toHaveCount(0);
    await expect(desk).toHaveText('Desk 4 Free');
    await expect(name).toHaveValue('Half a na');
    await expect(page).toHaveURL('/admin/floor-plan/2');
    const clearing = '/admin/floor-plan/2/clear';
    expect(posted).toEqual([clearing, clearing, '/admin/confirm', '/admin/confirm', clearing]);

    // It counts as one typed on the admin's own page: here, and wherever else it is asked for.
    await desk.getByRole('button').click();
    await expect(said).toHaveText('Nobody sits there.');
    await clear.click();
    await expect(said).toHaveText('The floor is empty.');
    expect(posted.slice(5)).toEqual([clearing]);
    // What can't be had is said as well.
    await page.route(`**${clearing}`, (route) => route.abort());
    await clear.click();
    await expect(said).toHaveText('Nothing was changed.');
    // A half typed name would hold the page back.
    await name.fill('');
    await page.reload();
    await expect(page.locator('.floor-desks li', { hasText: 'Free' })).toHaveCount(6);
    await page.goto('/admin/users/new');
    await expect(page.getByRole('heading', { name: 'Add User', level: 1 })).toBeVisible();
    expect(heard).toEqual([]);
});

/**
 * The plan's links to its own places behind the `#`, and the steps back and forward between them: nothing is asked and nothing
 * is drawn anew. So what was typed stays, and what a script did to the page.
 */
for (const typed of ['', 'Half a na']) {
    test(`a place of such a page behind the \`#\` is its own, ${typed ? 'with a name half typed' : 'with nothing typed'} in it`, async ({ page }) => {
        const heard = errors(page);
        /** What each question is answered with. One that isn't expected is said No to, and counted. */
        const answers: boolean[] = [];
        let asked = 0;
        page.on('dialog', (dialog) => {
            asked += 1;
            void (answers.shift() ? dialog.accept() : dialog.dismiss());
        });
        // So low that the form is out of sight while one looks at the desks.
        await page.setViewportSize({ width: 1280, height: 320 });
        await signIn(page, 'admin@example.test');
        await page.locator('#adminmenu').getByRole('link', { name: 'Floor plan' }).click();
        const name = page.getByLabel('Name', { exact: true });
        const desks = page.locator('.floor-desks');
        const toSeat = page.getByRole('link', { name: 'Give somebody a desk' });
        const toDesks = page.getByRole('link', { name: 'Up to the desks' });
        await name.fill(typed);
        // What a script of the page's would do: it keeps something in the page, and listens to where one goes.
        await page.evaluate(() => {
            const moves: string[] = [];
            document.querySelector('.floor-desks')?.setAttribute('data-stands', '');
            window.addEventListener('hashchange', () => moves.push(window.location.hash));
            Object.assign(window, { moves });
        });
        const moves = () => page.evaluate(() => (window as unknown as { moves: string[] }).moves.splice(0));
        const step = (by: number) => page.evaluate((by) => history.go(by), by);
        const stands = async (at: string) => {
            await expect(page).toHaveURL(`/admin/floor-plan${at}`);
            await expect(name).toHaveValue(typed);
            await expect(desks).toHaveAttribute('data-stands', '');
            await expect(current(page)).toHaveText('Floor plan');
        };
        const goes = async (way: () => Promise<unknown>, at: string) => {
            await way();
            await expect.poll(moves).toEqual([at]);
            await stands(at);
        };

        // Each step leads the view to where it was there. The field that was typed into may still be on its way into sight.
        await expect(async () => {
            await page.evaluate(() => window.scrollTo(0, 37));
            await page.waitForFunction(() => history.state?.documentScrollPosition?.top === 37, undefined, { timeout: 1_000 });
        }).toPass();
        await goes(() => toSeat.click(), '#floor-seat');
        await expect(name).toBeInViewport();
        await goes(() => toDesks.click(), '#floor-desks');
        await expect(desks.locator('li').first()).toBeInViewport();
        await goes(() => step(-1), '#floor-seat');
        await expect(name).toBeInViewport();
        await goes(() => step(-1), '');
        await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(37);
        await goes(() => step(1), '#floor-seat');
        await goes(() => step(1), '#floor-desks');
        await goes(() => step(-2), '');
        await goes(() => step(2), '#floor-desks');
        expect(asked).toBe(0);

        // What leads elsewhere is the admin's. Whoever stays is where they were, also where a script put that into the address.
        for (const at of typed ? ['#floor-desks', '#a-place-of-its-own'] : []) {
            await page.evaluate((at) => history.replaceState(history.state, '', at), at);
            await step(-3);
            await expect.poll(() => asked).toBe(1);
            asked = 0;
            await stands(at);
            // The page lies on top of the one that the step would have led to.
            await goes(() => toSeat.click(), '#floor-seat');
            await goes(() => toDesks.click(), '#floor-desks');
        }
        answers.push(true);
        await step(-3);
        await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
        expect(asked).toBe(typed ? 1 : 0);
        // No script of the page heard of a step that led out of it.
        expect(await moves()).toEqual([]);

        // The way back leads to the place, on a page that is drawn anew.
        await step(2);
        await expect(page).toHaveURL('/admin/floor-plan#floor-seat');
        await expect(desks).toBeVisible();
        await expect(desks).not.toHaveAttribute('data-stands');
        await expect(current(page)).toHaveText('Floor plan');
        // Also where a link to it was followed twice, for which a browser forgets what is kept of the place.
        await toSeat.click();
        await toSeat.click();
        await page.locator('#adminmenu').getByRole('link', { name: 'Cupboard' }).click();
        await expect(page.getByRole('heading', { level: 1 })).toHaveText('What is left in the cupboard');
        await step(-1);
        await expect(page).toHaveURL('/admin/floor-plan#floor-seat');
        await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 1');
        expect(heard).toEqual([]);
    });
}

/** A browser without `navigation` tells of no step: where one stands is then what the admin's router noted at the last. */
test('whoever stays on such a page is at the place they were, in an older browser too', async ({ page }) => {
    await page.addInitScript(() => Object.defineProperty(window, 'navigation', { value: undefined }));
    let asked = 0;
    page.on('dialog', (dialog) => {
        asked += 1;
        void dialog.dismiss();
    });
    await signIn(page, 'admin@example.test');
    await page.locator('#adminmenu').getByRole('link', { name: 'Floor plan' }).click();
    const name = page.getByLabel('Name', { exact: true });
    await name.fill('Half a na');
    await page.getByRole('link', { name: 'Give somebody a desk' }).click();
    await page.getByRole('link', { name: 'Up to the desks' }).click();
    await expect(page).toHaveURL('/admin/floor-plan#floor-desks');
    await page.evaluate(() => history.back());
    await expect(page).toHaveURL('/admin/floor-plan#floor-seat');
    expect(asked).toBe(0);
    await page.evaluate(() => history.go(-2));
    await expect.poll(() => asked).toBe(1);
    await expect(page).toHaveURL('/admin/floor-plan#floor-seat');
    await expect(name).toHaveValue('Half a na');
});

test('a page whose files do not come is shown without them', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await page.route(/plan\.(css|js)/, (route) => route.abort());
    await page.goto('/admin/floor-plan');
    await expect(page.locator('.floor-desks li')).toHaveCount(6);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 1');
    // Nor does it wait for a stylesheet that says nothing.
    await page.unroute(/plan\.(css|js)/);
    await page.route(/plan\.css/, () => {});
    await page.reload();
    await expect(page.locator('.floor-desks li')).toHaveCount(6);
    await page.unrouteAll({ behavior: 'ignoreErrors' });
    // Without the file that draws it, its place is empty, and the frame stands.
    await page.route(/frame\.js/, (route) => route.abort());
    await page.reload();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Floor 1');
    await expect(current(page)).toHaveText('Floor plan');
    await expect(page.locator('.floor-desks')).toHaveCount(0);
});
