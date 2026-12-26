import { createServer } from 'node:net';
import type { AddressInfo } from 'node:net';
import { expect, test, type BrowserContext, type Page } from '@playwright/test';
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
    await expect(page.getByRole('heading', { name: 'Print job', level: 1 })).toBeVisible();
    // Nothing of it is drawn before somebody asks for it.
    await expect(page.locator('iframe')).toHaveCount(0);
    await page.getByRole('button', { name: 'Show it as a page' }).click();
    await expect(page.frameLocator('iframe').getByRole('heading', { name: 'Hello from the desk' })).toBeVisible();
    await expect(page.locator('iframe')).toBeFocused();
    await expect(page.getByRole('group', { name: 'The page as it was sent' })).toHaveText('<h1>Hello from the desk</h1>');
    // Whoever doesn't trust the drawing reads what it was made from, in its place.
    await page.getByRole('button', { name: 'Show its HTML' }).click();
    await expect(page.getByRole('group', { name: 'The page as HTML' })).toHaveText('<h1>Hello from the desk</h1>');
    await expect(page.getByRole('group', { name: 'The page as HTML' })).toBeFocused();
    await expect(page.locator('iframe')).toHaveCount(0);
    await page.getByRole('link', { name: 'Back to Print Jobs' }).click();

    page.on('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Forget every job' }).click();
    await expect(page.getByRole('status')).toHaveText(/Every print job is forgotten/);
    await expect(page.getByText('No print jobs found.')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Forget every job' })).toHaveCount(0);
});

/** Something that listens, and counts who comes. */
async function listener() {
    const visits: string[] = [];
    const server = createServer((socket) => {
        visits.push('connected');
        socket.on('data', (data) => visits.push(String(data).split('\r\n')[0]!));
        socket.on('error', () => undefined);
        socket.end('HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n');
    });
    await new Promise<void>((ready) => server.listen(0, '127.0.0.1', ready));

    return { visits, at: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, close: () => server.close() };
}

const RED = 'data:image/gif;base64,R0lGODlhAQABAIAAAP8AAP///yH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==';

/** Prints `html` as a test page of a printer of its own, and opens the job's page. */
async function print(page: Page, html: string) {
    await addPrinter(page, named('Odd'));
    const card = page.getByRole('region', { name: 'Printer' });
    await card.getByLabel('What it says').fill(html);
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByRole('status')).toHaveText('Printed.');
    await page.goto('/admin/print-jobs');
    await page.getByRole('link', { name: /^View Job/ }).first().click();
    await page.getByRole('button', { name: 'Show it as a page' }).click();

    return page.frameLocator('iframe[title="The page"]');
}

test('HTML from elsewhere is drawn as a plain page, and does nothing', async ({ page, context }) => {
    const { visits, at, close } = await listener();
    await signIn(page);

    const loads = [
        `<html><head><base href="${at}/base/"><meta http-equiv="refresh" content="0;url=${at}/refresh">`,
        `<link rel="stylesheet" href="${at}/style.css"><link rel="preconnect" href="${at}">`,
        `<style>@import url(${at}/import.css);h1{color:rgb(1,2,3);background:url(${at}/background)}</style></head>`,
        `<body><h1>A page</h1><img alt="A red dot" src="${RED}"><img src="${at}/pixel" srcset="${at}/large 2x">`,
        `<iframe src="${at}/frame"></iframe><object data="${at}/object"></object><video poster="${at}/poster"></video>`,
        // The page round it may show the site's own pictures. This one may not: it would tell the site who reads what.
        `<img src="/own-picture">`,
    ].join('');
    await page.route('**/own-picture', async (route) => {
        visits.push(route.request().url());
        await route.fulfill({ status: 204 });
    });
    const inside = await print(page, loads);
    await expect(inside.getByRole('heading', { name: 'A page' })).toHaveCSS('color', 'rgb(0, 0, 0)');
    // A picture is what is said in its place, also one the text brings along.
    await expect(inside.getByText('A red dot')).toBeVisible();
    await expect(inside.locator('img')).toHaveCount(0);

    const acts = [
        `<h1>Acts</h1><script>parent.document.title='taken';fetch('${at}/script')</script>`,
        `<img src="x" onerror="top.location='${at}/onerror'"><form action="${at}/form"><button>Send</button></form>`,
        `<a href="${at}/out">Out</a> <a target="_top" href="${at}/top">Top</a> <a href="/admin/notes">In</a>`,
        `<svg width="50" height="20"><a xlink:href="${at}/drawn"><text y="15">Drawn</text></a></svg>`,
        // Read once this is a style. Written down and read again it is a link, and a page that sends itself on.
        `<form><math><mtext></form><form><mglyph><style></math><a href="${at}/hidden">Hidden</a>`,
        `<meta http-equiv="refresh" content="0;url=${at}/later">`,
    ].join('');
    const acting = await print(page, acts);
    await expect(acting.getByRole('heading', { name: 'Acts' })).toBeVisible();
    await expect(page).toHaveTitle(/^Print job/);
    const title = await page.title();
    await expect(acting.getByRole('button')).toHaveCount(0);
    await expect(acting.locator('body')).toContainText('Send');
    // A link says where it leads. No address is on it: a browser may look the name up as soon as the page is drawn,
    // and connect when the link is pressed.
    await expect(acting.getByText('Out', { exact: true })).toHaveAttribute('title', `${at}/out`);
    expect(await acting.locator('html').evaluate((page) => page.outerHTML)).not.toMatch(/<[^>]*\s(href|src|style)=/i);
    // A drawing isn't something a letter is written with.
    await expect(acting.getByText('Drawn')).toHaveCount(0);
    for (const name of ['Out', 'Top', 'In']) await acting.getByText(name, { exact: true }).click();
    await page.waitForTimeout(1500);
    await expect(acting.getByRole('heading', { name: 'Acts' })).toBeVisible();
    expect(await page.title()).toBe(title);
    await expect(page).toHaveURL(/\/admin\/print-jobs\/\d+\/card$/);
    expect(context.pages()).toHaveLength(1);
    expect(visits).toEqual([]);

    // And the listener was there all the time.
    await fetch(at);
    expect(visits.length).toBeGreaterThan(0);
    await page.evaluate(() => fetch('/own-picture'));
    expect(visits.at(-1)).toMatch(/own-picture$/);
    close();
});

test('no part of a page that nothing here can look into is drawn', async ({ page }) => {
    const { visits, at, close } = await listener();
    await signIn(page);
    const link = `<a href="${at}/link">Read more</a>`;
    const hint = `<link rel="preconnect" href="${at}">`;
    // Each of these holds a link, or a hint to connect, that isn't in the page a script can read: in a part of the
    // page of its own, in a page of its own, and in a drawing that writes the address when it is shown.
    const hidden = [
        '<h1>Offers</h1>',
        `<div><template shadowrootmode="open">${hint}${link}</template></div>`,
        `<table><tr><td><div><template shadowrootmode="closed">${hint}${link}</template></div></table>`,
        `<iframe srcdoc='${hint}${link}'></iframe>`,
        `<svg width="200" height="40"><a><text y="20">Read more</text><set attributeName="href" to="${at}/set"/></a></svg>`,
        `<svg><foreignObject><div><template shadowrootmode="open">${hint}${link}</template></div></foreignObject></svg>`,
        `<p>The end</p>`,
    ].join('');
    const drawn = await print(page, hidden);
    await expect(drawn.getByText('The end')).toBeVisible();
    // Playwright looks into the parts of a page that a script can't.
    await expect(drawn.getByText('Read more')).toHaveCount(0);
    await expect(drawn.locator('iframe, svg, template, link')).toHaveCount(0);
    await page.waitForTimeout(1500);
    expect(visits).toEqual([]);

    await fetch(at);
    expect(visits.length).toBeGreaterThan(0);
    close();
});

test('a page that would hold the browser is not drawn, and the rest of its card is there', async ({ page }) => {
    await signIn(page);
    // A kilobyte, which a browser reads as twelve thousand elements: what is open when a paragraph ends is opened again
    // in the next one.
    const open = [...'abcdefghijklmnopqrstuvw'].map((one) => `<b ${one}><i ${one}><u ${one}><s ${one}>`).join('');
    await addPrinter(page, named('Odd'));
    const card = page.getByRole('region', { name: 'Printer' });
    await card.getByLabel('What it says').fill(`<p>${open}${'<p>x'.repeat(130)}`);
    await card.getByRole('button', { name: 'Print' }).click();
    await expect(card.getByRole('status')).toHaveText('Printed.');
    await page.goto('/admin/print-jobs');
    await page.getByRole('link', { name: /^View Job/ }).first().click();
    await expect(page.getByRole('group', { name: 'The page as it was sent' })).toBeVisible();
    await page.getByRole('button', { name: 'Show it as a page' }).click();
    await expect(page.getByText("This can't be shown as a page")).toBeVisible({ timeout: 10_000 });
    await expect(page.locator('iframe')).toHaveCount(0);
    await page.getByRole('button', { name: 'Show its HTML' }).click();
    await expect(page.getByRole('group', { name: 'The page as HTML' })).toContainText('<b a><i a>');
});

test('a letter keeps its words, and nothing of its looks', async ({ page }) => {
    const { visits, at, close } = await listener();
    await signIn(page);
    // As a word processor writes it, and with a picture for finer screens, which Firefox would fetch on its own.
    const words = await print(
        page,
        [
            `<title>Not a word of it</title><p>Meet me in <st1:city>Rome</st1:city> on <o:p>Monday</o:p>.</p>`,
            `<hgroup><h1>Winter sale</h1></hgroup><p>All <output>paid</output></p><script>1</script>`,
            `<img alt="Our shop" srcset="${at}/large 2x"><form><textarea>12 Via Roma</textarea></form>`,
            `<details><summary>Terms</summary>all of them</details></template><p>The end</p>`,
        ].join(''),
    );
    for (const text of ['Meet me in Rome on Monday.', 'All paid', 'Our shop', '12 Via Roma', 'all of them', 'The end'])
        await expect(words.getByText(text)).toBeVisible();
    await expect(words.getByRole('heading', { name: 'Winter sale' })).toBeVisible();
    await expect(words.getByText('Not a word of it')).toHaveCount(0);

    const styled = await print(
        page,
        [
            `<style>.big{font-size:90px;color:#010203}*{display:none!important}</style><h1><font size="7">Big</font></h1>`,
            `<p class="big" id="own" dir="rtl" style="color:#fff;background:url(${at}/own);width:50%">Bye</p>`,
            `<table border="9" height="100%"><tr><th width="9000" colspan="2" rowspan="9">Both</th></tr>`,
            `<tr><td colspan="1000">Total</td><td bgcolor="red">9.00</td></tr></table><ul><li>One</li></ul>`,
        ].join(''),
    );
    await expect(styled.locator('body')).not.toContainText('font-size');
    await expect(styled.getByText('Big')).toHaveCSS('font-size', '24px');
    await expect(styled.getByText('Bye')).toHaveCSS('color', 'rgb(0, 0, 0)');
    await expect(styled.getByText('Bye')).toHaveCSS('display', 'block');
    await expect(styled.getByRole('listitem')).toBeVisible();
    // What each element says of itself: one cell how many columns it is wide and how many rows high, and nothing else at all.
    const said = await styled.locator('body').evaluate((body) =>
        [...body.querySelectorAll('*')].flatMap((one) => [...one.attributes].map(({ name, value }) => `${one.localName} ${name}=${value}`)),
    );
    expect(said).toEqual(['th colspan=2', 'th rowspan=9']);
    await page.waitForTimeout(500);
    expect(visits).toEqual([]);
    close();
});

test('no letter holds the browser', async ({ page }) => {
    await signIn(page);
    let letter = '';
    // Longer than what can be typed on the card it is printed from.
    await page.route(/\/admin\/print-jobs\/\d+\/card$/, async (route) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: (await answer.text()).replaceAll('LETTER', () => letter) });
    });
    // Many of a pair, and a pair in every cell, hold nobody.
    letter = `<p>${'(555) 010-1234<br>'.repeat(3_000)}</p>`;
    const drawn = await print(page, 'LETTER<b>Hello</b>');
    await expect(drawn.getByText('Hello')).toBeVisible();
    const again = async (one: string) => {
        letter = one;
        await page.reload();
        await page.getByRole('button', { name: 'Show it as a page' }).click();
    };
    // Each of these held one browser or another for minutes, or ended its tab.
    for (const one of [
        '<table height=100%><tr><td height=100%>'.repeat(40),
        `<table>${`<tr>${'<td colspan=1000 rowspan=65534>x'.repeat(20)}`.repeat(300)}</table>`,
        `<style>div{display:inline-table}</style>${'<div>'.repeat(400)}`,
        '<big><h1><div>'.repeat(70),
    ]) {
        await again(one);
        await expect(drawn.getByText('Hello')).toBeVisible({ timeout: 10_000 });
    }
    for (const one of [
        `<style>${'b{'.repeat(50_000)}</style>`,
        // Four thousand elements as they are written, and a hundred thousand once no button is round the paragraphs.
        `<p>${'<b><i><u><s><em><strong><code><tt>'.repeat(3)}${'<button><p>x</button>'.repeat(4_000)}`,
        `<style>${':not('.repeat(20_000)}</style>`,
        `<b style='--x:${'{)'.repeat(90_000)}'></b>`,
        `<picture><source media='${'(/*)*/'.repeat(30_000)}'></picture>`,
        `<svg><style>${'b&#123;'.repeat(27_000)}</style></svg>`,
        `<picture><source media='${'(&lpar;)'.repeat(20_000)}'></picture>`,
    ]) {
        await again(one);
        await expect(page.getByText("This can't be shown as a page")).toBeVisible({ timeout: 10_000 });
    }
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
    await expect(page).toHaveURL(edit);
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

test('Enter held too long, or pressed twice, deletes nothing', async ({ page }) => {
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
    await page.getByRole('button', { name: 'Delete' }).click();
    await asked.getByRole('button', { name: 'OK' }).click();
    await expect(page).toHaveURL(/\/admin\/printers$/);
    expect(deletions).toBe(1);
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

test('a letter drawn as a page has the numbers, the cells and the links of its HTML', async ({ page }) => {
    await signIn(page);
    const frame = await print(
        page,
        '<base href="https://evil.example/"><ol start="4" type="a"><li>Four</li><li value="9">Nine</li></ol>' +
            '<table><tr><td rowspan="12">Saturday</td><td>Room 1</td></tr><tr><td>120</td></tr></table>' +
            '12<form>34</form>56<select><option>One</option><option>Two</option></select>' +
            '<p><a href="/login">Sign in</a> <a href="https://a.example/x"><img src="x"></a> <a href="/b"><img src="x" alt="A door"></a> <a name="top"></a></p>',
    );
    await expect(frame.locator('ol')).toHaveAttribute('start', '4');
    await expect(frame.locator('ol')).toHaveAttribute('type', 'a');
    await expect(frame.locator('li').nth(1)).toHaveAttribute('value', '9');
    await expect(frame.locator('td').first()).toHaveAttribute('rowspan', '12');
    expect(await frame.locator('body').innerText()).toMatch(/12\s*\n34\s*\n56\s*\nOne\s*\nTwo/);
    await expect(frame.getByText('Sign in')).toHaveAttribute('title', 'https://evil.example/login');
    await expect(frame.getByText('(a link without words)')).toHaveCount(1);
    await expect(frame.getByText('(a link without words)')).toHaveAttribute('title', 'https://a.example/x');
    await expect(frame.getByText('A door')).toHaveAttribute('title', 'https://evil.example/b');
});

test('the words of a letter stand in the order they are read, and its cells end somewhere', async ({ page }) => {
    await signIn(page);
    const turned = await print(
        page,
        '<p>Pay \u202eelpmaxe.knab\u202c now <img alt="to \u2067shop\u2069" src="x"></p><map name="m"><area href="/x" alt="or \u202dcall"></map>',
    );
    await expect(turned.locator('p').first()).toHaveText(/^Pay elpmaxe\.knab now to shop$/);
    await expect(turned.locator('a')).toHaveText('or call');
    expect(await turned.locator('body').textContent()).not.toMatch(/[\u202a-\u202e\u2066-\u2069]/);
    const cells = (many: number) => `<table>${'<tr><td rowspan="99">Hello</td></tr>'.repeat(many)}</table>`;
    await expect((await print(page, cells(20))).locator('td')).toHaveCount(20);
    await print(page, cells(21));
    await expect(page.getByText("This can't be shown as a page")).toBeVisible();
});

test('a drawn link says the host it leads to, whatever stands in front of it', async ({ page }) => {
    await signIn(page);
    const long = 'a'.repeat(2_100);
    const letter =
        `<base href=x><p><a href='https://bank.example${' '.repeat(2_100)}@evil.example/'>One</a> <a href=https://bank.example@evil.example/in>Two</a> ` +
        `<a href=https://${long}:b@evil.example/>Three</a> <a href=https://${long}.example/>Four</a> <a href='${' '.repeat(2_100)}https://evil.example/'>Five</a> ` +
        `<a href='${' '.repeat(2_100)}/moc.knab\u202e'>Six</a></p><map name=m><area href=https://evil.example/map alt=Seven></map><form action=https://evil.example/form>Eight</form>`;
    // Longer than what can be typed on the card it is printed from.
    await page.route(/\/admin\/print-jobs\/\d+\/card$/, async (route) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: (await answer.text()).replaceAll('LETTER', () => letter) });
    });
    const frame = await print(page, 'LETTER');
    const leads = (words: string) => expect(frame.getByText(words, { exact: true }));
    await leads('One').toHaveAttribute('title', 'https://evil.example/');
    await leads('Two').toHaveAttribute('title', 'https://evil.example/in');
    await leads('Three').toHaveAttribute('title', 'https://evil.example/');
    await leads('Four').toHaveAttribute('title', /^\(nowhere/);
    await leads('Five').toHaveAttribute('title', 'https://evil.example/');
    await leads('Six').toHaveAttribute('title', '/moc.knab');
    await leads('Seven').toHaveAttribute('title', 'https://evil.example/map');
    await expect(page.frameLocator('iframe').locator('body')).toContainText('goes to https://evil.example/form');
});

test('a text of one long word is drawn in seconds, and an ordinary one as it is', async ({ page }) => {
    test.setTimeout(180_000);
    await signIn(page);
    let letter = '';
    // Longer than what can be typed on the card it is printed from.
    await page.route(/\/admin\/print-jobs\/\d+\/card$/, async (route) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: (await answer.text()).replaceAll('LETTER', () => letter) });
    });
    await print(page, 'LETTER');
    const again = async (one: string) => {
        letter = one;
        const begun = Date.now();
        await page.reload();
        await page.getByRole('button', { name: 'Show it as a page' }).click();

        return begun;
    };
    const sent = page.getByRole('group', { name: 'The page as it was sent' });

    // Neither a table without spaces nor a text without them in Chinese is broken anywhere.
    const cells = `<table><tr>${'<td>Saturday</td>'.repeat(30)}</tr></table><p>${'今天的会议改到下午三点。'.repeat(20)}</p>`;
    await again(cells);
    await expect(page.frameLocator('iframe').locator('td')).toHaveCount(30);
    await expect(page.frameLocator('iframe').locator('br')).toHaveCount(0);
    await expect(sent).toHaveText(cells);

    for (const [nth, one] of [
        'a\ufe0f'.repeat(48_000),
        '\u0628\u064e'.repeat(48_000),
        `<b>${'W</b><b>'.repeat(9_000)}</b>`,
        `<i>${'\u202ea\u202c'.repeat(30_000)}</i>`,
        '漢\ufe0f'.repeat(30_000),
        // Spaces that end no line, and signs of Chinese and Japanese that no line begins with.
        'a\ufe0f\ufeff'.repeat(25_000),
        '々\ufe0f'.repeat(30_000),
        // Words both ways: with signs beside each space, with a space between two words now and then, and as many as are drawn.
        '\u05e9 ,a ,1 .'.repeat(9_000),
        '\u05e9( a( 1( '.repeat(9_000),
        '\u05e9( a a '.repeat(9_900),
        '\u05e9[a\u05e9(1] a '.repeat(4_900),
        '\u2067a( \u2069'.repeat(9_900),
        '\u05e9( a'.repeat(30_000),
    ].entries()) {
        const begun = await again(one);
        await expect(sent.or(page.getByText("This can't be shown")).first()).toBeVisible({ timeout: 20_000 });
        await expect(page.getByRole('heading', { name: 'Print job', level: 1 })).toBeVisible();
        expect(Date.now() - begun, `letter ${nth}`).toBeLessThan(15_000);
    }

    // An ordinary letter with words both ways, numbers and brackets has no line ends of ours.
    const both = 'שלום Ada, הזמנה 1234 (שני פריטים) נשלחה ב-12.5. Your order (2 items) is on its way.\n'.repeat(40);
    await again(both);
    await expect(sent).toHaveText(both);
    await expect(sent.locator('br')).toHaveCount(0);

    // Each link is read with the base, which is its host alone when it is long.
    const links = page.frameLocator('iframe').locator('a');
    for (const [base, leads] of [
        [`https://b.example/${'漢'.repeat(60_000)}/`, 'https://b.example/a'],
        [`https://${'b'.repeat(60_000)}.example/`, 'a'],
        [`https://${'漢'.repeat(60_000)}.example/`, 'a'],
    ]) {
        await again(`<base href=${base}>${'<a href=a>a</a> '.repeat(7_000)}`);
        await expect(links).toHaveCount(7_000, { timeout: 15_000 });
        await expect(links.last()).toHaveAttribute('title', leads!);
    }

    // Each element a word stands in is split where the direction changes. Those of a line are drawn a few deep, links all.
    await again(`<i>${'<b><i>'.repeat(40)}<a href=https://a.example/>${'\u05d0 a 1 '.repeat(6_000)}</a>`);
    const link = page.frameLocator('iframe').locator('i a');
    await expect(link).toHaveAttribute('title', 'https://a.example/', { timeout: 20_000 });
    expect(await link.evaluate((one) => one.closest('body')!.querySelectorAll('i, b').length)).toBe(12);

    // Each of so many different letters is looked for in all fonts.
    let different = '';
    for (let code = 0x4e00; code < 0x4e00 + 7_000; code++) different += String.fromCharCode(code);
    await again(different);
    await expect(page.getByText("This can't be shown as a page")).toBeVisible();
    await expect(page.getByText("This can't be shown: there is too much in it.")).toBeVisible();

    // All that a card says is counted together: a sender's name is on it before anybody presses anything.
    const half = different.slice(0, 3_500);
    await page.unroute(/\/admin\/print-jobs\/\d+\/card$/);
    await page.route(/\/admin\/print-jobs\/\d+\/card$/, async (route) => {
        const answer = await route.fetch();
        const body = (await answer.text()).replace(/Odd \d+/g, half).replaceAll('LETTER', different.slice(3_500));
        await route.fulfill({ response: answer, body });
    });
    await page.reload();
    await expect(page.getByText(half.slice(0, 50)).first()).toBeVisible();
    await expect(page.getByText("This can't be shown: there is too much in it.")).toBeVisible();
});

test('a form, a button and a drawing in a letter say where they lead and that they are there', async ({ page }) => {
    await signIn(page);
    let letter = '';
    await page.route(/\/admin\/print-jobs\/\d+\/card$/, async (route) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: (await answer.text()).replaceAll('LETTER', () => letter) });
    });
    await print(page, 'LETTER');
    const body = page.frameLocator('iframe').locator('body');
    const evil = 'https://evil.example/pay';
    for (const [one, says] of [
        [`<form action='https://bank.example/pay'><button formaction='${evil}'>Pay</button></form>`, [`(goes to ${evil})`, 'Pay', 'goes to https://bank.example/pay']],
        [`<form action='https://bank.example/pay'><input type=image alt=Pay formaction='${evil}'></form>`, [`Pay (goes to ${evil})`]],
        [`<form action='https://bank.example/pay'><input type=submit value=Pay form=f></form><form id=f action='${evil}'></form>`, [`Pay (goes to ${evil})`]],
        [`<table><form action='${evil}'><tr><td><input value='Your PIN'></form></table>`, [`goes to ${evil}`, 'Your PIN']],
        [`<svg><base href='https://bank.example/'></svg><base href='https://evil.example/'><form action=pay>x</form>`, [`goes to ${evil}`, 'a drawing that isn’t shown']],
        [`<math><base href='https://bank.example/'></math><base href='https://evil.example/'><form action=pay>x</form>`, [`goes to ${evil}`]],
        [`<form action=pay><button type=button formaction='${evil}'>No</button></form>`, ['No']],
    ] as const) {
        letter = one;
        await page.reload();
        await page.getByRole('button', { name: 'Show it as a page' }).click();
        for (const words of says) await expect(body, one).toContainText(words);
    }
    await expect(body).not.toContainText(evil);
});

test('the answer to a press says why, whatever stands in the card', async ({ page }) => {
    await signIn(page);
    await addPrinter(page, named('Odd letters'));
    let different = '';
    for (let code = 0x4e00; code < 0x4e00 + 5_960; code++) different += String.fromCharCode(code);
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
