import { createServer } from 'node:net';
import type { AddressInfo } from 'node:net';
import { expect, test, type Page } from '@playwright/test';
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
    // Deleting it from its own form takes the password too, and says so there.
    page.on('dialog', (dialog) => void dialog.accept());
    await page.getByRole('button', { name: 'Delete' }).click();
    await expect(alert).toHaveText('Type your password to go on.');
    await expect(page).toHaveURL(/\/admin\/printers\/\d+\/edit$/);
    await password.fill(PASSWORD);
    await page.getByRole('button', { name: 'Delete' }).click();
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
    // What each element says of itself: one cell how many columns it is wide, and nothing else at all.
    const said = await styled.locator('body').evaluate((body) =>
        [...body.querySelectorAll('*')].flatMap((one) => [...one.attributes].map(({ name, value }) => `${one.localName} ${name}=${value}`)),
    );
    expect(said).toEqual(['th colspan=2']);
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

    // While the password counts, a step back is drawn from what the browser kept.
    await dashboard();
    await page.goBack();
    await expect(sent).toBeVisible();
    expect(asked).toEqual([]);

    // Then it kept nothing, and the server is asked whether it may still be shown.
    // The clock goes on without a timer, as it does while the machine sleeps.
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
