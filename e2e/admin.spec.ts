import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

async function signIn(page: Page, email: string, password = PASSWORD) {
    await page.goto('/admin');
    await expect(page).toHaveURL('/admin/login');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(password);
    await page.getByRole('button', { name: 'Log In' }).click();
}

test('a guest lands on the styled sign-in page', async ({ page }) => {
    await page.goto('/admin');

    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByRole('heading', { name: 'OTW Admin' })).toBeVisible();
    await expect(page).toHaveTitle('Log In · OTW Admin');
    // The stylesheet loaded: the form sits in WordPress's narrow column.
    const width = await page.locator('#login').evaluate((element) => element.getBoundingClientRect().width);
    expect(width).toBeLessThan(400);
    await expect(page.locator('#adminmenu')).toHaveCount(0);
});

test("the site's own logo, icon, colour and footer line are the admin's", async ({ page }) => {
    // The example site names all four (e2e/serve.sh), and serves the picture itself.
    await page.goto('/admin/login');

    const logo = page.locator('#login h1 img');
    await expect(logo).toHaveAttribute('src', '/brand/logo.svg');
    await expect(logo).toHaveAttribute('alt', 'OTW Admin');
    // The picture loaded, under the admin's content security policy.
    expect(await logo.evaluate((image: HTMLImageElement) => image.complete && image.naturalWidth)).toBe(120);
    await expect(page.locator('head link[rel="icon"]')).toHaveAttribute('href', '/brand/logo.svg');
    const green = 'rgb(10, 125, 92)';
    await expect(page.getByRole('button', { name: 'Log In' })).toHaveCSS('background-color', green);

    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();

    await expect(page.locator('#footer-left')).toHaveText('Kept by the example site.');
    await expect(page.locator('head link[rel="icon"]')).toHaveAttribute('href', '/brand/logo.svg');
    // The current menu item is in the site's colour, and so is a screen's main button.
    await expect(page.locator('#adminmenu li.wp-has-current-submenu > a')).toHaveCSS('background-color', green);
    await page.locator('#adminmenu').getByRole('link', { name: 'Users' }).click();
    await page.getByRole('link', { name: 'Add User' }).first().click();
    await expect(page.getByRole('button', { name: 'Add User' })).toHaveCSS('background-color', green);
});

test('a wrong password is refused with a message', async ({ page }) => {
    await signIn(page, 'admin@example.test', 'not-the-password');

    await expect(page.getByRole('alert')).toContainText('These credentials do not match our records.');
    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByLabel('Password')).toHaveValue('');
});

test('an administrator signs in, moves around without reloading, and signs out', async ({ page }) => {
    await signIn(page, 'admin@example.test');

    await expect(page).toHaveURL('/admin');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await expect(page.locator('#wpadminbar')).toContainText('Howdy, Ada Admin');
    const dashboard = page.locator('#adminmenu').getByRole('link', { name: 'Dashboard' });
    await expect(dashboard).toHaveAttribute('aria-current', 'page');

    // A click in the menu is an Inertia visit: the document, and this mark on it, stay.
    await page.evaluate(() => {
        (window as unknown as { mark: string }).mark = 'kept';
    });
    const visit = page.waitForResponse((response) => response.url().endsWith('/admin') && response.request().method() === 'GET');
    await dashboard.click();
    expect((await visit).status()).toBe(200);
    expect(await page.evaluate(() => (window as unknown as { mark?: string }).mark)).toBe('kept');

    // The folded menu is remembered across a full reload.
    await page.getByRole('button', { name: 'Collapse Menu' }).click();
    await expect(page.locator('.cms-admin')).toHaveClass(/folded/);
    await page.reload();
    await expect(page.locator('.cms-admin')).toHaveClass(/folded/);
    await page.locator('#collapse-button').click();
    await expect(page.locator('.cms-admin')).not.toHaveClass(/(^| )folded/);

    await page.getByRole('button', { name: /Howdy, Ada Admin/ }).click();
    await page.getByRole('button', { name: 'Log Out' }).click();
    await expect(page).toHaveURL('/admin/login');

    await page.goto('/admin');
    await expect(page).toHaveURL('/admin/login');
});

test('an account that may not enter is not signed in, and is told what a wrong password is told', async ({ page }) => {
    await signIn(page, 'reader@example.test');

    await expect(page.getByRole('alert')).toContainText('These credentials do not match our records.');
    await expect(page).toHaveURL('/admin/login');
    await expect(page.locator('#adminmenu')).toHaveCount(0);
    await expect(page.locator('body')).not.toContainText('Howdy');

    // No session came of it: the admin still sends them to sign in.
    await page.goto('/admin');
    await expect(page).toHaveURL('/admin/login');
});

test('after signing out, the Back button shows nothing of the admin', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await page.locator('#adminmenu').getByRole('link', { name: 'Users' }).click();
    await expect(page.locator('.wp-list-table')).toContainText('cara@example.test');
    await page.locator('#adminmenu').getByRole('link', { name: 'Accounts' }).click();
    await expect(page.locator('.wp-list-table')).toContainText('Bob Reader');

    await page.evaluate(() => {
        (window as unknown as { mark: string }).mark = 'kept';
    });
    await page.getByRole('button', { name: /Howdy, Ada Admin/ }).click();
    await page.getByRole('button', { name: 'Log Out' }).click();
    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByLabel('Email Address')).toBeVisible();
    // Signing out loads the sign-in page as a new document. The one that showed the lists is gone,
    // and with it everything it held in memory.
    expect(await page.evaluate(() => (window as unknown as { mark?: string }).mark)).toBeUndefined();
    const left = await page.evaluate(() => document.documentElement.outerHTML);
    expect(left).not.toContain('cara@example.test');
    expect(left).not.toContain('Bob Reader');

    for (const _ of [1, 2, 3]) {
        await page.goBack();
        // Whatever the browser kept, it can't be read without the key that signing out threw away.
        await expect(page).toHaveURL('/admin/login');
        await expect(page.locator('body')).not.toContainText('Howdy');
        await expect(page.locator('body')).not.toContainText('cara@example.test');
        await expect(page.locator('body')).not.toContainText('Bob Reader');
    }
});

test('a sign-out that says what is left leaves nothing of the page before it', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await expect(page.getByRole('button', { name: /Howdy, Ada Admin/ })).toBeVisible();
    await page.goto('/admin/users');
    await expect(page.locator('.wp-list-table')).toContainText('cara@example.test');
    // As the server answers while something else holds the account (tests/signing.rs).
    await page.route('**/admin/logout', async (route) => {
        const message = 'Your session in this browser is ended.';
        const admin = { name: 'Admin', root: '/admin', menu: [], user: null };
        const props = { errors: {}, admin, error: { status: 503, message } };
        await route.fulfill({
            status: 503,
            headers: { 'X-Inertia': 'true', 'Content-Type': 'application/json' },
            body: JSON.stringify({ component: 'Error', props, url: '/admin/logout', version: '', clearHistory: true }),
        });
    });
    await page.getByRole('button', { name: /Howdy, Ada Admin/ }).click();
    await page.getByRole('button', { name: 'Log Out' }).click();
    await expect(page.getByText('Your session in this browser is ended.')).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.outerHTML)).not.toContain('cara@example.test');
});

test('a session that never typed the password is asked for it before users and roles', async ({ page, context }) => {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByLabel('Remember Me').check();
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();

    // The browser comes back another day: the session is gone, and the remember cookie opens a new one.
    const remembered = (await context.cookies()).filter((cookie) => cookie.name.startsWith('remember_'));
    expect(remembered).toHaveLength(1);
    await context.clearCookies();
    await context.addCookies(remembered);
    await page.goto('/admin/users');
    await expect(page.getByRole('heading', { name: 'Users', level: 1 })).toBeVisible();

    // Reading is open to it. The forms, and what they change, are not.
    await page.getByRole('link', { name: 'Add User' }).click();
    await expect(page).toHaveURL('/admin/confirm');
    await expect(page.getByRole('heading', { name: 'Confirm your password', level: 1 })).toBeVisible();
    await page.getByLabel('Your password').fill('not-the-password');
    await page.getByRole('button', { name: 'Confirm' }).click();
    await expect(page.locator('#confirm-password-error')).toHaveText("That isn't your password.");
    await expect(page.getByLabel('Your password')).toHaveValue('');
    await page.goto('/admin/roles/new');
    await expect(page).toHaveURL('/admin/confirm');

    // Typed, it leads to the form that was asked for, and the others open too.
    await page.getByLabel('Your password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Confirm' }).click();
    await expect(page).toHaveURL('/admin/roles/new');
    await expect(page.getByRole('heading', { name: 'Add Role', level: 1 })).toBeVisible();
    await page.goto('/admin/users/new');
    await expect(page.getByRole('heading', { name: 'Add User', level: 1 })).toBeVisible();
});

test('the admin works over plain HTTP under a name of its own', async ({ page, baseURL }) => {
    // The same application, asked for by a name: the browser is told where the name leads (playwright.config.ts).
    const named = `http://admin.example.test:${new URL(baseURL ?? '').port}`;
    // A browser gives a page the means to encrypt only over HTTPS or on this machine's own names.
    // Asked to encrypt its history without them, the admin's page stopped at the sign-in form.
    const problems: string[] = [];
    page.on('pageerror', (error) => problems.push(error.message));
    await page.goto(`${named}/admin`);
    expect(await page.evaluate(() => window.isSecureContext)).toBe(false);
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    await page.locator('#adminmenu').getByRole('link', { name: 'Users' }).click();
    await expect(page.getByRole('heading', { name: 'Users', level: 1 })).toBeVisible();
    await expect(page).toHaveURL(`${named}/admin/users`);
    await expect(page.locator('.wp-list-table')).toContainText('cara@example.test');
    await page.locator('#adminmenu').getByRole('link', { name: 'Accounts' }).click();
    await expect(page.locator('.wp-list-table')).toContainText('Bob Reader');
    expect(problems).toEqual([]);

    // Nothing is encrypted in the history here. Signing out still leaves nothing to go back to: it
    // loads a new document, and every step back asks the server, which has no session to answer for.
    await page.getByRole('button', { name: /Howdy, Ada Admin/ }).click();
    await page.getByRole('button', { name: 'Log Out' }).click();
    await expect(page).toHaveURL(`${named}/admin/login`);
    for (const _ of [1, 2, 3]) {
        await page.goBack();
        await expect(page).toHaveURL(`${named}/admin/login`);
        await expect(page.locator('body')).not.toContainText('Howdy');
        await expect(page.locator('body')).not.toContainText('cara@example.test');
        await expect(page.locator('body')).not.toContainText('Bob Reader');
    }
});

test('a document the browser kept is loaded again when it is shown', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    // A browser may keep a whole document and show it again on a step back, without asking the server: after
    // signing out, that would be the admin, shown to whoever sits down next. The test browser keeps none, so the
    // event a browser sends with a kept document is sent by hand. The document must be thrown away for it.
    await page.evaluate(() => {
        (window as unknown as { kept: boolean }).kept = true;
    });
    const loaded = page.waitForEvent('load');
    await page.evaluate(() => {
        window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
    });
    await loaded;
    expect(await page.evaluate(() => (window as unknown as { kept?: boolean }).kept)).toBeUndefined();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
});

test("the admin's pages keep to their content security policy", async ({ page }) => {
    const refused: string[] = [];
    page.on('console', (message) => {
        if (message.text().includes('Content Security Policy')) refused.push(message.text());
    });

    await signIn(page, 'admin@example.test');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    for (const screen of ['Users', 'Roles', 'Packages', 'Accounts']) {
        await page.locator('#adminmenu').getByRole('link', { name: screen }).click();
        await expect(page.getByRole('heading', { name: screen, level: 1 })).toBeVisible();
    }
    await page.goto('/admin/users/new');
    await expect(page.getByRole('heading', { name: 'Add User', level: 1 })).toBeVisible();
    // The policy is there, and nothing the pages do runs into it.
    const response = await page.goto('/admin');
    expect(response?.headers()['content-security-policy']).toContain("script-src 'self'");
    expect(response?.headers()['cache-control']).toContain('no-store');
    expect(refused).toEqual([]);
});

test("the site's own pages are untouched", async ({ page }) => {
    const response = await page.goto('/');

    expect(response?.status()).toBe(200);
    await expect(page.locator('body')).toHaveText("The site's own home page.");
    expect(await page.locator('link[rel=stylesheet], script[src]').count()).toBe(0);
});

test('the items under another are shown beside it, and below it while its section is open', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    const scans = page.locator('#adminmenu > li').filter({ hasText: 'Add Scan' });
    const inside = scans.locator('.wp-submenu');
    const add = inside.getByRole('link', { name: 'Add Scan' });
    await expect(scans).toHaveCount(1);

    // From another section they fly out while the pointer is on the item, or the keyboard is.
    await expect(inside).toBeHidden();
    await scans.hover();
    await expect(add).toBeVisible();
    await page.getByRole('heading', { name: 'Dashboard', level: 1 }).hover();
    await expect(inside).toBeHidden();
    await scans.getByRole('link', { name: 'Scans', exact: true }).focus();
    await expect(add).toBeVisible();
    await page.keyboard.press('Tab');
    await expect(inside.getByRole('link', { name: 'All Scans' })).toBeFocused();
    await page.keyboard.press('Tab');
    await page.keyboard.press('Enter');

    // On one of them the section is open, the page's own item is the current one, and no other is.
    await expect(page).toHaveURL('/admin/scans/new');
    await page.locator('#wpbody-content').hover();
    await expect(scans).toHaveClass(/wp-has-current-submenu/);
    await expect(add).toBeVisible();
    await expect(page.locator('#adminmenu [aria-current="page"]')).toHaveText(['Add Scan']);
    await inside.getByRole('link', { name: 'All Scans' }).click();
    await expect(page).toHaveURL('/admin/scans');
    await expect(page.locator('#adminmenu [aria-current="page"]')).toHaveText(['All Scans']);

    // Folded, the section is an icon, and its items fly out under its name.
    await page.getByRole('button', { name: 'Collapse Menu' }).click();
    await page.locator('#wpbody-content').hover();
    await expect(inside).toBeHidden();
    await scans.hover();
    await expect(inside.locator('.wp-submenu-head')).toHaveText('Scans');
    await expect(add).toBeVisible();

    // Another section has none of it.
    const users = page.locator('#adminmenu > li').filter({ hasText: 'Users' });
    await expect(users).not.toHaveClass(/wp-has-submenu/);
    await expect(users.locator('.wp-submenu a')).toHaveCount(0);
});

test('the end of a menu that is longer than the window can be reached, and a menu that fits stays in view', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    const first = page.locator('#adminmenu').getByRole('link', { name: 'Dashboard', exact: true });
    const last = page.getByRole('button', { name: 'Collapse Menu' });
    const end = await last.evaluate((button) => Math.ceil(button.getBoundingClientRect().bottom));
    // On a page that is shorter than the menu, and on one that is longer.
    for (const path of ['/admin', '/admin/accounts']) {
        await page.setViewportSize({ width: 1280, height: end - 20 });
        await page.goto(path);
        await expect(first).toBeInViewport({ ratio: 1 });
        await expect(last).not.toBeInViewport({ ratio: 1 });
        await page.mouse.move(700, 300);
        await page.mouse.wheel(0, 10_000);
        await expect(last).toBeInViewport({ ratio: 1 });

        await page.setViewportSize({ width: 1280, height: end + 20 });
        await page.goto(path);
        await page.mouse.wheel(0, 10_000);
        await expect.poll(() => page.evaluate(() => window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 1)).toBe(true);
        for (const item of [first, last]) await expect(item).toBeInViewport({ ratio: 1 });
        // Under the bar at the top, or with the space above it that a page has which doesn't scroll.
        expect([32, 44]).toContain(await page.locator('#adminmenuwrap').evaluate((menu) => menu.getBoundingClientRect().top));
    }
});

test('a list has its own entry above what a package puts under it', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    // The settings screen under Notes was added alone: "All Notes" is the admin's.
    const notes = page.locator('#adminmenu > li').filter({ hasText: 'Reminders' });
    const inside = notes.locator('.wp-submenu a');
    await notes.hover();
    await expect(inside).toHaveText(['All Notes', 'Reminders']);
    await inside.first().click();
    await expect(page).toHaveURL('/admin/notes');
    await expect(page.locator('#adminmenu [aria-current="page"]')).toHaveText(['All Notes']);
});

test('what belongs to no item stands under one of the admin’s own, each at its place and with an icon', async ({ page, browser }) => {
    await signIn(page, 'admin@example.test');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    const named = (name: string) =>
        page.locator('#adminmenu > li').filter({ has: page.locator('.wp-menu-name', { hasText: new RegExp(`^${name}$`) }) });
    const names = await page.locator('#adminmenu > li .wp-menu-name').allTextContents();
    // Before the packages and behind the roles, as WordPress has them round Plugins and Users.
    expect(names.slice(names.indexOf('Appearance'), names.indexOf('Appearance') + 2)).toEqual(['Appearance', 'Packages']);
    expect(names.indexOf('Settings')).toBeGreaterThan(names.indexOf('Roles'));

    const icon = (name: string) => named(name).locator('.wp-menu-image path').getAttribute('d');
    const general = await icon('Tasks');
    for (const [name, inside] of [['Appearance', 'Letterhead'], ['Settings', 'Phone']] as const) {
        expect(await icon(name)).not.toBe(general);
        await named(name).hover();
        await expect(named(name).locator('.wp-submenu a')).toHaveText([inside]);
        // The item itself leads to the first page under it.
        await named(name).locator('a.menu-top').click();
        await expect(page.getByRole('heading', { name: inside, level: 1 })).toBeVisible();
        await expect(named(name)).toHaveClass(/wp-menu-open/);
        await expect(page.locator('#adminmenu [aria-current="page"]')).toHaveText([inside]);
    }

    // Whoever may open nothing under them has neither.
    const other = await (await browser.newContext()).newPage();
    await signIn(other, 'dev@example.test');
    await expect(other.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    for (const name of ['Appearance', 'Settings']) {
        await expect(other.locator('#adminmenu').getByText(name, { exact: true })).toHaveCount(0);
    }
    await other.context().close();
});

test('someone who may open only a page under an item is led to it', async ({ page }) => {
    await signIn(page, 'cara@example.test');

    // Cara adds scans and may not see their list: the item stands, and leads to what is hers.
    const scans = page.locator('#adminmenu').getByRole('link', { name: 'Scans' });
    await expect(scans).toHaveCount(1);
    await scans.click();
    await expect(page).toHaveURL('/admin/scans/new');
    await expect(scans).toHaveAttribute('aria-current', 'page');
});

test('a menu icon named after something every object has is drawn as the general icon', async ({ page }) => {
    await signIn(page, 'admin@example.test');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    // The next page's data names icons that are no icon of the admin's, as a package's menu item could.
    const names = ['constructor', 'toString', '__proto__', 'hasOwnProperty', 'no-such-icon'];
    await page.route('**/admin/users', async (route) => {
        const answer = await route.fetch();
        const data = await answer.json();
        // Only the top items show an icon: one under another has none.
        const top = data.props.admin.menu.filter((item: { under?: string }) => item.under === undefined);
        top.forEach((item: { icon: string }, index: number) => {
            item.icon = names[index] ?? item.icon;
        });
        await route.fulfill({ response: answer, json: data });
    });
    const problems: string[] = [];
    page.on('pageerror', (error) => problems.push(error.message));
    await page.locator('#adminmenu').getByRole('link', { name: 'Users', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Users', level: 1 })).toBeVisible();

    const drawn = await page
        .locator('#adminmenu .wp-menu-image svg path')
        .evaluateAll((paths) => paths.map((path) => path.getAttribute('d')));
    expect(drawn.length).toBeGreaterThanOrEqual(names.length);
    // The last of the five is a name nothing has: its shape is the general icon's, and so is each of the others'.
    const general = drawn[names.length - 1];
    expect(general).toBeTruthy();
    expect(drawn.slice(0, names.length)).toEqual(names.map(() => general));
    expect(problems).toEqual([]);
});

test("a page that fits in the window doesn't scroll", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 1600 });
    const scrolls = () => page.evaluate(() => document.documentElement.scrollHeight - window.innerHeight);
    await page.goto('/admin/login');
    await expect(page.getByRole('heading', { name: 'OTW Admin' })).toBeVisible();
    expect(await scrolls(), 'the sign-in page').toBe(0);

    await signIn(page, 'admin@example.test');
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
    expect(await scrolls(), 'the dashboard').toBe(0);
});
