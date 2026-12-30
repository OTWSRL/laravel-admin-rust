import { createServer, type Server } from 'node:http';
import { type AddressInfo } from 'node:net';
import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { linkIn, mailsTo, open, shut } from './outbox';
import { withBoxes } from './still';

/**
 * "Lost your password?", from the link under the sign-in form to signing in with the new password: what a person sees,
 * and where a browser leaves the link's secret. The site's mail goes into a file, which reaches somebody while it is
 * there. Each test has a person of its own, since links to one person wait for each other.
 */

const ANOTHER = ' e2e-only-password-2 ';
/** The example site's own colour: see e2e/serve.sh. */
const GREEN = 'rgb(10, 125, 92)';

test.beforeEach(open);
test.afterEach(shut);

async function signIn(page: Page, email: string, password = PASSWORD) {
    await page.goto('/admin/login');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(password);
    await page.getByRole('button', { name: 'Log In' }).click();
}

/** A new administrator, and the page signed in as the one who added them. */
async function somebody(page: Page, engine: string): Promise<{ name: string; email: string }> {
    const run = `${engine}-${Date.now().toString(36)}`;
    const [name, email] = [`Lou ${run}`, `lou-${run}@example.test`];
    await signIn(page, 'admin@example.test');
    await expect(page).toHaveURL('/admin');
    await page.goto('/admin/users/new');
    await page.getByLabel('Name').fill(name);
    await page.getByLabel('Email').fill(email);
    await page.locator('#field-password').fill(PASSWORD);
    await page.locator('#field-role').selectOption('administrator');
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.getByRole('status')).toHaveText('User added.');

    return { name, email };
}

/** Everything a browser told anybody in an address or a `Referer`, and each problem a page had. */
function told(page: Page) {
    const heard = { asked: [] as string[], problems: [] as string[] };
    page.on('request', (request) => {
        heard.asked.push(request.url(), request.headers()['referer'] ?? '');
    });
    page.on('pageerror', (error) => heard.problems.push(String(error)));
    page.on('console', (message) => {
        if (/Content.Security.Policy|Refused to/i.test(message.text())) heard.problems.push(message.text());
    });

    return heard;
}

async function ask(page: Page, email: string) {
    await page.goto('/admin/login/lost-password');
    await page.getByLabel('Email Address').fill(email);
    await page.getByRole('button', { name: 'Get New Password' }).click();
    await expect(page.getByRole('status')).toContainText('If an account with that address can sign in here');
}

async function type(page: Page, first: string, second = first) {
    await page.getByLabel('New password', { exact: true }).fill(first);
    await page.getByLabel('Confirm new password').fill(second);
    await page.getByRole('button', { name: 'Save Password' }).click();
}

test('a person who lost their password has a link mailed, sets a new one, and signs in with it', async ({
    page,
    browserName,
}) => {
    const { email } = await somebody(page, browserName);
    await page.context().clearCookies();
    const heard = told(page);

    await page.goto('/admin/login');
    await page.getByRole('link', { name: 'Lost your password?' }).click();
    await expect(page).toHaveURL('/admin/login/lost-password');
    await expect(page).toHaveTitle(/^Lost Password · /);
    await expect(page.getByText('You will get an email with a link to set a new password.')).toBeVisible();
    // It looks as the sign-in page does, and shows nothing but its own words.
    await expect(page.getByRole('button', { name: 'Get New Password' })).toHaveCSS('background-color', GREEN);
    await expect(page.locator('body')).toHaveText(/^\s*Type your email address\./);
    await expect(page.getByLabel('Email Address')).toBeFocused();
    await page.getByLabel('Email Address').fill(email);
    await page.keyboard.press('Enter');
    await expect(page.getByRole('status')).toContainText('If an account with that address can sign in here');
    // Said once, and loading the page again sends nothing again.
    await page.reload();
    await expect(page.getByRole('status')).toHaveCount(0);

    const [mail] = await mailsTo(email, 1);
    const address = linkIn(mail!);
    const secret = address.split('#')[1]!;
    await page.goto(address);
    await expect(page.locator('#whose')).toHaveText(email);
    await expect(page.getByLabel('New password', { exact: true })).toBeFocused();
    // The address no longer has it, for whoever looks at the screen or copies it.
    await expect(page).toHaveURL('/admin/login/new-password');
    await expect(page.getByRole('button', { name: 'Save Password' })).toHaveCSS('background-color', GREEN);

    await type(page, ANOTHER, `${ANOTHER}x`);
    await expect(page.getByRole('alert')).toHaveText("The two passwords aren't the same. Type the new one twice.");
    await expect(page.getByLabel('Confirm new password')).toBeFocused();
    await type(page, 'short');
    await expect(page.getByRole('alert')).toHaveText('Password must be at least 8 characters.');
    const box = page.getByLabel('New password', { exact: true });
    await expect(box).toBeFocused();
    await expect(box).toHaveAttribute('type', 'password');
    await page.getByLabel('Show the password').check();
    await expect(box).toHaveAttribute('type', 'text');
    await type(page, ANOTHER);
    await expect(page).toHaveURL('/admin/login');
    await expect(page.getByRole('status')).toHaveText('Your password has been reset. Log in with the new one.');

    // Back in the history stands no page with the link.
    await page.goBack();
    // Firefox comes back here before the page is another one.
    await expect(page).toHaveURL('/admin/login/lost-password');
    await expect(page.locator('body')).not.toContainText(secret);
    expect(await page.evaluate(() => location.href + JSON.stringify(history.state))).not.toContain(secret);

    await signIn(page, email);
    await expect(page.locator('#login-error, [role=alert]').first()).toBeVisible();
    await withBoxes(page, () => signIn(page, email, ANOTHER));
    await expect(page).toHaveURL('/admin');
    const [, notice] = await mailsTo(email, 2);
    expect(notice!.subject).toContain('Your password was changed');

    // The link is used up, and says how to go on.
    await page.context().clearCookies();
    await page.goto(address);
    await expect(page.getByRole('alert')).toContainText("This link doesn't work any more.");
    await expect(page.getByLabel('New password', { exact: true })).toBeHidden();
    await page.getByRole('link', { name: 'Get a new link' }).click();
    await expect(page).toHaveURL('/admin/login/lost-password');

    expect(heard.problems).toEqual([]);
    const signature = secret.split('.')[2]!;
    // The address this test itself went to has it, behind the `#`, which no browser sends.
    expect(heard.asked.filter((one) => one.split('#')[0]!.includes(signature))).toEqual([]);
});

test('a link that went through a mail service works, or says what to do', async ({ page, browserName }) => {
    const { email } = await somebody(page, browserName);
    await page.context().clearCookies();
    await ask(page, email);
    const [mail] = await mailsTo(email, 1);
    const address = linkIn(mail!);
    // What such a service does: the button leads to its own address, which counts and then sends on.
    const service: Server = createServer((request, response) => {
        const to = new URL(request.url!, 'http://service.example').searchParams.get('to')!;
        response.writeHead(302, { Location: to }).end();
    });
    await new Promise<void>((ready) => service.listen(0, '127.0.0.1', ready));
    const through = (to: string) =>
        `http://127.0.0.1:${(service.address() as AddressInfo).port}/click?to=${encodeURIComponent(to)}`;
    try {
        const [bare, secret] = address.split('#') as [string, string];
        for (const sent of [
            address,
            `${address}?utm_source=mail`,
            `${address}&ct=1`,
            `${bare}?utm_source=mail&click=7#${secret}`,
        ]) {
            await page.goto(through(sent));
            await expect(page.locator('#whose'), sent).toHaveText(email);
            await expect(page).toHaveURL('/admin/login/new-password');
        }
        // One that drops what stands behind the `#`: the page can't know the link, and says what helps.
        await page.goto(through(bare));
        await expect(page.getByRole('alert')).toContainText('copy the whole address from the email');
        await expect(page.getByLabel('New password', { exact: true })).toBeHidden();
        // As the mail has it to copy, it works.
        await page.goto('about:blank');
        await page.goto(address);
        await expect(page.locator('#whose')).toHaveText(email);
    } finally {
        service.close();
    }
});

test('beside somebody else who is signed in the page says that it is done', async ({ page, browserName }) => {
    const { email } = await somebody(page, browserName);
    await ask(page, email);
    const [mail] = await mailsTo(email, 1);
    await page.goto(linkIn(mail!));
    await expect(page.locator('#whose')).toHaveText(email);
    // The administrator who added them is still signed in here, stays so, and becomes nobody else.
    await type(page, ANOTHER);
    await expect(page.getByRole('status')).toHaveText('Your password has been reset.');
    await expect(page.getByLabel('New password', { exact: true })).toBeHidden();
    await page.goto('/admin/profile');
    await expect(page.getByLabel('Email')).toHaveValue('admin@example.test');
});

test('the page works after its session ended', async ({ page, browserName, baseURL }) => {
    // Over plain HTTP under a name of its own a browser doesn't say where a form comes from, so the session's token has
    // to. Only Chromium is told where the name leads: see playwright.config.ts.
    test.skip(browserName !== 'chromium');
    const { email } = await somebody(page, browserName);
    await page.context().clearCookies();
    await ask(page, email);
    const [mail] = await mailsTo(email, 1);
    const named = `http://admin.example.test:${new URL(baseURL ?? '').port}`;
    await page.goto(linkIn(mail!).replace(/^https?:\/\/[^/]+/, named));
    await expect(page.locator('#whose')).toHaveText(email);
    await page.context().clearCookies();
    const answers: number[] = [];
    page.on('response', (response) => {
        if (response.request().method() === 'POST') answers.push(response.status());
    });
    await type(page, ANOTHER);
    await expect(page).toHaveURL(`${named}/admin/login`);
    await expect(page.getByRole('status')).toContainText('Your password has been reset.');
    expect(answers).toEqual([403, 200]);
});

test('a manager has a link sent from the list and from the edit screen', async ({ page, browserName }) => {
    const { name, email } = await somebody(page, browserName);
    await page.goto(`/admin/users?s=${encodeURIComponent(email)}`);
    const row = page.getByRole('row').filter({ hasText: email });
    await row.hover();
    await row.getByRole('button', { name: 'Send password reset' }).click();
    await expect(page.getByRole('status')).toHaveText(`A link to set a new password is on its way to ${name}.`);
    const [mail] = await mailsTo(email, 1);
    expect(mail!.text).toContain('Someone who manages the users of this site sent you a link');

    await page.goto(`/admin/users?s=${encodeURIComponent(email)}`);
    await row.hover();
    await row.getByRole('link', { name: 'Edit', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Edit User' })).toBeVisible();
    await page.getByRole('button', { name: 'Send password reset' }).click();
    await expect(page.getByRole('status')).toHaveText(`A link to set a new password is on its way to ${name}.`);
    await mailsTo(email, 2);

    // Ticked, as any bulk action is run.
    await page.goto(`/admin/users?s=${encodeURIComponent(email)}`);
    await row.getByRole('checkbox').check();
    await page.locator('select[name="action"]').first().selectOption('send_reset');
    await page.getByRole('button', { name: 'Apply' }).first().click();
    await expect(page.getByRole('status')).toHaveText(`A link to set a new password is on its way to ${name}.`);
    await mailsTo(email, 3);

    // Not offered for oneself: one's own password is on one's Profile.
    await page.goto('/admin/users?s=admin@example.test');
    const own = page.getByRole('row').filter({ hasText: 'admin@example.test' });
    await expect(own).toBeVisible();
    await expect(own.getByRole('button', { name: 'Send password reset' })).toHaveCount(0);
});

test('where mail reaches nobody the page says so to everybody, and a manager is told', async ({ page, browserName }) => {
    const { email } = await somebody(page, browserName);
    shut();
    await page.goto(`/admin/users?s=${encodeURIComponent(email)}`);
    const row = page.getByRole('row').filter({ hasText: email });
    await row.hover();
    await row.getByRole('button', { name: 'Send password reset' }).click();
    await expect(page.getByRole('alert')).toContainText("This site can't send email at the moment, so no link was sent.");
    await page.context().clearCookies();
    await page.goto('/admin/login/lost-password');
    await expect(page.getByText("This site can't send email at the moment")).toBeVisible();
    await expect(page.getByRole('button', { name: 'Get New Password' })).toHaveCount(0);
    await page.getByRole('link', { name: 'Log in' }).click();
    await expect(page).toHaveURL('/admin/login');
});
