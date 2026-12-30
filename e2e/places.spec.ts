import { expect, request, test, type Locator, type Page } from '@playwright/test';
import net from 'node:net';
import { PASSWORD } from '../playwright.config';

/**
 * What a person sees when their upload finds no place among the uploads on their way, against the application
 * itself: the places are really taken, by uploads this test sends and holds back, and every answer the page gets
 * is the application's own. The application answers such an upload at once, while the browser is still sending
 * the file, and closes the connection. Chromium hands that answer to the page. WebKit does at times, and at others
 * reports a lost connection or never ends the request; Firefox mostly reports a lost connection and nothing else. Where the page has the
 * answer it sends the file again; where it knows only of a lost connection it says so, and sends nothing (see
 * playwright.config.ts for running Firefox and WebKit).
 *
 * The page sends a file again only when it knows that nothing of it was kept. So the second half of this file
 * cuts connections and answers in the application's place itself, through a small proxy of its own in front of
 * the application: a 502 while the file is being sent is tried again; one after the whole file was sent is not,
 * since the application may have taken the file; and neither is a lost connection, whenever it is lost, nor a 503
 * or a 504. What is counted is how often the file reached the application, never what the page says of it.
 */

async function signIn(page: Page, email = 'admin@example.test', origin = '', password = PASSWORD) {
    await page.goto(`${origin}/admin`);
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(password);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

const run = Date.now().toString(36);

/** A session of `email`, for requests this test sends by hand: its cookies and the token a page would send. */
async function sessionOf(baseURL: string, email: string): Promise<{ cookie: string; token: string }> {
    const api = await request.newContext({ baseURL });
    try {
        await api.get('/admin/login');
        const tokenOf = async () => {
            const cookie = (await api.storageState()).cookies.find((one) => one.name === 'XSRF-TOKEN');
            return decodeURIComponent(cookie?.value ?? '');
        };
        const entered = await api.post('/admin/login', {
            data: { email, password: PASSWORD },
            headers: { 'X-XSRF-TOKEN': await tokenOf() },
            maxRedirects: 0,
        });
        expect([302, 303]).toContain(entered.status());
        const cookies = (await api.storageState()).cookies;

        return { cookie: cookies.map((one) => `${one.name}=${one.value}`).join('; '), token: await tokenOf() };
    } finally {
        await api.dispose();
    }
}

interface Held {
    /** The status the upload was answered with, once it was. */
    answered: Promise<number>;
    /** Sends what was held back. */
    finish(): void;
    /** Gives the upload up. */
    close(): void;
}

/**
 * Starts an upload of `bytes` to the scans and holds its end back, as a slow line does: the upload has its
 * place for as long as this lets it. A byte goes every few seconds, so the application goes on waiting.
 */
function hold(baseURL: string, who: { cookie: string; token: string }, bytes: number, name: string): Held {
    const { hostname, port, host } = new URL(baseURL);
    const boundary = '----held-back-by-the-test';
    const body = Buffer.concat([
        Buffer.from(
            `--${boundary}\r\nContent-Disposition: form-data; name="file"; filename="${name}"\r\n` +
                'Content-Type: application/octet-stream\r\n\r\n',
        ),
        Buffer.alloc(bytes, 0x61),
        Buffer.from(`\r\n--${boundary}--\r\n`),
    ]);
    const kept = 4096;
    let sent = body.length - kept;
    const socket = net.connect(Number(port), hostname);
    socket.write(
        `POST /admin/scans/upload HTTP/1.1\r\nHost: ${host}\r\nCookie: ${who.cookie}\r\nX-XSRF-TOKEN: ${who.token}\r\n` +
            `Accept: application/json\r\nContent-Type: multipart/form-data; boundary=${boundary}\r\n` +
            `Content-Length: ${body.length}\r\nConnection: close\r\n\r\n`,
    );
    socket.write(body.subarray(0, sent));
    const trickle = setInterval(() => {
        if (sent < body.length - 64) socket.write(body.subarray(sent, (sent += 1)));
    }, 5000);
    const answered = new Promise<number>((resolve) => {
        let heard = '';
        socket.on('data', (data) => {
            heard += data.toString('latin1');
            const status = /^HTTP\/1\.1 (\d{3})/.exec(heard);
            if (status) resolve(Number(status[1]));
        });
        socket.on('error', () => resolve(0));
        socket.on('close', () => resolve(0));
    });

    return {
        answered,
        finish() {
            clearInterval(trickle);
            socket.write(body.subarray(sent));
            sent = body.length;
        },
        close() {
            clearInterval(trickle);
            socket.destroy();
        },
    };
}

/** Takes every place the application has for uploads: two other people, two held uploads each. */
async function takeEveryPlace(baseURL: string): Promise<Held[]> {
    const held: Held[] = [];
    for (const email of ['cara@example.test', 'dev@example.test']) {
        const who = await sessionOf(baseURL, email);
        for (const number of [1, 2]) held.push(hold(baseURL, who, 200_000, `held-${number}-${run}.bin`));
    }
    // They are taken once a small upload of someone else's is told to come back.
    const probe = await request.newContext({ baseURL });
    try {
        const ada = await sessionOf(baseURL, 'admin@example.test');
        await expect
            .poll(
                async () => {
                    const answer = await probe.post('/admin/scans/upload', {
                        headers: { Cookie: ada.cookie, 'X-XSRF-TOKEN': ada.token, Accept: 'application/json' },
                        multipart: { file: { name: `probe-${run}.bin`, mimeType: 'application/octet-stream', buffer: Buffer.from('x') } },
                    });
                    return answer.status();
                },
                { timeout: 20_000 },
            )
            .toBe(429);
    } finally {
        await probe.dispose();
    }

    return held;
}

/**
 * Whether an upload of the page's was told to come back, or lost its connection: the ways the word of an upload
 * that was turned away reaches the page. Where these tests are run through a proxy, the proxy now and then
 * answers 502 for the copy that hung up on it.
 */
const turnedAway = (answer: string) => answer === '429' || answer === '502' || answer.startsWith('failed');

/** The largest file the example's scans take: site/src/files.rs. */
const LARGEST = 16 * 1024 * 1024;

/** What the line says of a file that may have been taken, for all the page knows. */
const LOOK = 'The connection was lost. Look whether this file is there before you send it again.';

/** What it says of a file that was turned away for who sent it: true for whoever is signed in again, too. */
const TURNED_AWAY =
    'This file was not uploaded, because you were signed out or your access changed. ' +
    'Open the admin in a new tab, sign in if it asks you to, then upload the file here again.';

/**
 * Whether this engine tells the page of a lost connection, and of no answer, when an answer comes while the file
 * is still being sent. Firefox mostly does. WebKit does at times, on Linux and on a Mac (macOS 27.3), and at others
 * hands the answer on, as Chromium always does.
 */
const losesAnEarlyAnswer = () => test.info().project.name !== 'chromium';

/**
 * Whether the line has ended with that word. For an upload that the application turned away it can, in two
 * cases. The browser handed on no answer and only a lost connection: see `losesAnEarlyAnswer`. Or, where these
 * tests are run through a proxy, the proxy answered 502 in the application's place, and the whole file had gone
 * by then. The page can't tell either from a copy that took the file and went away, so it sends nothing again.
 * The other engines hand the application's own answer on: run straight at it, as ./test-all.sh runs these tests,
 * the line never ends so in them, and this fails if it does.
 */
async function endedWithLook(line: Locator, seen: string[]): Promise<boolean> {
    if (!((await line.textContent()) ?? '').includes(LOOK)) return false;
    const last = seen.at(-1) ?? '';
    expect(last === '502' || (losesAnEarlyAnswer() && last.startsWith('failed'))).toBe(true);

    return true;
}

/** Every answer and every failure of the page's own uploads, in order. */
function uploadsOf(page: Page): string[] {
    const seen: string[] = [];
    const mine = (url: string) => url.endsWith('/admin/scans/upload');
    page.on('response', (response) => {
        if (mine(response.url())) seen.push(String(response.status()));
    });
    page.on('requestfailed', (failed) => {
        if (mine(failed.url())) seen.push(`failed: ${failed.failure()?.errorText ?? '?'}`);
    });

    return seen;
}

/** Drops files of `bytes` on the upload box, all at once. They are made in the page: three megabytes are not carried there. */
async function drop(page: Page, names: string | string[], bytes: number) {
    await page.evaluate(
        ({ names, bytes }) => {
            const carried = new DataTransfer();
            for (const name of names) {
                carried.items.add(new File([new Uint8Array(bytes).fill(0x61)], name, { type: 'application/octet-stream' }));
            }
            document
                .querySelector('.admin-drop')
                ?.dispatchEvent(new DragEvent('drop', { dataTransfer: carried, bubbles: true, cancelable: true }));
        },
        { names: [names].flat(), bytes },
    );
}

/** Counts the uploads the page starts. */
function triesOf(page: Page): () => number {
    let tries = 0;
    page.on('request', (asked) => {
        if (asked.method() === 'POST' && asked.url().endsWith('/admin/scans/upload')) tries += 1;
    });

    return () => tries;
}

test('a file of three megabytes that finds no place is sent again by the page, and taken once a place is free', async ({ page, baseURL }) => {
    test.setTimeout(120_000);
    await signIn(page);
    await page.goto('/admin/scans/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await expect(page.getByText('Maximum upload file size: 16 MB.')).toBeVisible();
    const seen = uploadsOf(page);
    const tries = triesOf(page);

    const held = await takeEveryPlace(baseURL!);
    try {
        await drop(page, `waits-${run}.bin`, 3_000_000);
        const line = page.locator('.admin-uploads li');
        await expect(line).toHaveCount(1);
        // The application turns the upload away while it is still being sent. Where its answer reaches the page,
        // the page goes on: it sends the file a second time, and the line keeps its bar. Where only a lost
        // connection does, the line ends with the word to look.
        await expect.poll(() => seen.length, { timeout: 30_000 }).toBeGreaterThan(0);
        expect(turnedAway(seen[0]!)).toBe(true);
        await expect.poll(async () => tries() >= 2 || ((await line.textContent()) ?? '').includes(LOOK), { timeout: 20_000 }).toBe(true);
        if (await endedWithLook(line, seen)) return;
        await expect(line.locator('progress')).toHaveCount(1);
        // The others' uploads end, and the next try is taken.
        for (const one of held) one.finish();
        for (const one of held) expect(await one.answered).toBe(201);
        await expect(line).toContainText('Uploaded', { timeout: 40_000 });
        await expect(line.locator('progress')).toHaveCount(0);
        expect(seen.at(-1)).toBe('201');
        // Everything on the way was the application turning the upload away.
        expect(seen.slice(0, -1).filter((answer) => !turnedAway(answer))).toEqual([]);
    } finally {
        for (const one of held) one.close();
    }
});

test('a file that keeps finding no place is given up after six tries, and the line says so', async ({ page, baseURL }) => {
    test.setTimeout(150_000);
    await signIn(page);
    await page.goto('/admin/scans/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    const seen = uploadsOf(page);
    const tries = triesOf(page);

    const held = await takeEveryPlace(baseURL!);
    try {
        await drop(page, `never-${run}.bin`, 3_000_000);
        const line = page.locator('.admin-uploads li');
        // The page waits 1, 2, 4, 8 and 16 seconds between its tries: half a minute and what six tries take.
        // What it says in the end is what it knows: the application's own answer where the browser handed it
        // on, and otherwise that the connection was lost, or that there was no place.
        await expect(line).toContainText(
            /Too many uploads are on their way\. Try this file again in a moment\.|The connection was lost, or the site had no place for this upload\. Try again\.|The connection was lost\. Look whether/,
            { timeout: 100_000 },
        );
        await expect(line.locator('progress')).toHaveCount(0);
        if (await endedWithLook(line, seen)) expect(tries()).toBeLessThanOrEqual(6);
        else expect(tries()).toBe(6);
        expect(seen.filter((answer) => !turnedAway(answer))).toEqual([]);
        // Where the application's own word reached the page last, the line says that word: the page notes a
        // refusal's status as it arrives, also in an engine that never ends such a request.
        if (seen.at(-1) === '429') await expect(line).toContainText('Too many uploads are on their way. Try this file again in a moment.');
        // The places were held all the while: none of the four was answered.
        const still = await Promise.race([Promise.all(held.map((one) => one.answered)), new Promise((resolve) => setTimeout(() => resolve('held'), 500))]);
        expect(still).toBe('held');
    } finally {
        for (const one of held) one.close();
    }
    // With the places free again the same screen takes a file at once.
    await drop(page, `after-${run}.bin`, 3_000_000);
    await expect(page.locator('.admin-uploads li').nth(1)).toContainText('Uploaded', { timeout: 30_000 });
});

test('a file larger than the screen takes is said at once, with nothing of it sent', async ({ page }) => {
    await signIn(page);
    await page.goto('/admin/scans/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    const seen = uploadsOf(page);
    let sent = 0;
    page.on('request', (asked) => {
        if (asked.url().endsWith('/admin/scans/upload')) sent += 1;
    });

    await drop(page, `too-large-${run}.bin`, LARGEST + 1);
    const line = page.locator('.admin-uploads li');
    await expect(line).toContainText(`too-large-${run}.bin exceeds the maximum upload size for this site.`);
    // And one at the limit is sent, and taken.
    await drop(page, `at-the-limit-${run}.bin`, LARGEST);
    await expect(page.locator('.admin-uploads li').nth(1)).toContainText('Uploaded', { timeout: 30_000 });
    expect(sent).toBe(1);
    expect(seen).toEqual(['201']);
});

test('someone who was signed out meanwhile drops a file of three megabytes, and the line ends with what happened', async ({ page }) => {
    test.setTimeout(150_000);
    await signIn(page);
    await page.goto('/admin/scans/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    const seen = uploadsOf(page);

    // The session ends elsewhere, as when the person signs out in another tab.
    const token = (await page.context().cookies()).find((one) => one.name === 'XSRF-TOKEN');
    const out = await page.request.post('/admin/logout', {
        headers: { 'X-XSRF-TOKEN': decodeURIComponent(token?.value ?? '') },
        maxRedirects: 0,
    });
    expect(out.status()).toBeLessThan(400);

    // The application reads no upload for a guest: it answers while the file is still being sent, and closes.
    // An engine hands that answer on, reports a lost connection, or never ends the request. Whichever it is, the
    // line ends, and says what the page knows: that the person is signed out, or, where only a lost connection
    // reached it, that.
    await drop(page, `signed-out-${run}.bin`, 3_000_000);
    const line = page.locator('.admin-uploads li');
    await expect(line).toHaveCount(1);
    await expect(line.locator('progress')).toHaveCount(0, { timeout: 100_000 });
    if (!(await endedWithLook(line, seen))) {
        await expect(line).toContainText(
            /because you were signed out or your access changed\.|The connection was lost, or the site had no place for this upload\. Try again\./,
        );
    }
    // Where the application's own word reached the page, the line says that word, and not what is said of a
    // connection that was lost: the page notes a refusal's status as it arrives.
    if (seen.includes('401')) await expect(line).toContainText(TURNED_AWAY);
    expect(seen.filter((answer) => answer !== '401' && answer !== '502' && !answer.startsWith('failed'))).toEqual([]);
    // Files behind it are not left waiting on it: they are sent, and answered the same. Of those that came together one
    // line says why.
    await drop(page, [1, 2, 3].map((number) => `behind-it-${number}-${run}.bin`), 1000);
    const said = page.locator('.admin-uploads .admin-said');
    await expect(said).toHaveCount(4);
    await expect(page.locator('.admin-uploads progress')).toHaveCount(0, { timeout: 20_000 });
    expect((await said.allTextContents()).slice(1)).toEqual([
        TURNED_AWAY,
        'This file was not uploaded either.',
        'This file was not uploaded either.',
    ]);

    // They do as it says, and this page goes on as it stands.
    const other = await page.context().newPage();
    await signIn(other);
    await drop(page, `signed-in-again-${run}.bin`, 1000);
    await expect(page.locator('.admin-uploads li').nth(4)).toContainText('Uploaded');
});

/**
 * What the test's own proxy does with an upload: hands it on, cuts its connection, answers it itself, or lets
 * the application take the file and then says in its place what a proxy says for a copy that went away, or
 * loses the connection so many milliseconds after the answer began. Or it hands on only the upload's beginning until
 * something was done, as a slow line does, or nothing of it till then, as a proxy does that collects a request first.
 */
type Turn = 'on' | 'cut while sending' | { takenThenLost: number } | { until: Promise<void>; handsOn: 'its beginning' | 'nothing' } | '502 while sending' | '429 cut short' | 'taken, then 502' | 503 | 504;

interface Front {
    /** Where the proxy listens. */
    origin: string;
    /**
     * How many uploads reached the proxy, how many of them it handed on to the application, and how many of
     * those the application answered `201`: it took the file. The page talks to the proxy alone, so the second
     * is the count of uploads the application received.
     */
    uploads(): number;
    handedOn(): number;
    taken(): number;
    close(): Promise<void>;
}

/**
 * A proxy in front of the application, for one test: every request is handed on as it arrives, and the uploads
 * to the scans are dealt with by `turns`, one after the other, and handed on once those are used up. Each
 * connection carries one request, so that none passes unseen.
 */
async function front(baseURL: string, turns: Turn[]): Promise<Front> {
    const application = new URL(baseURL);
    let uploads = 0;
    let handedOn = 0;
    let taken = 0;
    // Every connection the proxy has, so that none outlives the test that made it.
    const open = new Set<net.Socket>();
    const server = net.createServer((client) => {
        open.add(client);
        client.on('close', () => open.delete(client));
        let head = Buffer.alloc(0);
        let decided = false;
        client.on('error', () => undefined);
        const decide = (data: Buffer) => {
            head = Buffer.concat([head, data]);
            const end = head.indexOf('\r\n\r\n');
            if (end < 0) return;
            decided = true;
            client.off('data', decide);
            const lines = head.subarray(0, end).toString('latin1').split('\r\n');
            const upload = lines[0] === 'POST /admin/scans/upload HTTP/1.1';
            const turn: Turn = upload ? (turns.shift() ?? 'on') : 'on';
            if (upload) uploads += 1;
            const length = Number(lines.find((line) => /^content-length:/i.test(line))?.split(':')[1] ?? 0);
            let arrived = head.length - (end + 4);
            if (turn === 'cut while sending') {
                // Some of the file has arrived, and the rest is on its way.
                client.on('data', (more: Buffer) => {
                    arrived += more.length;
                    if (arrived > 200_000) client.destroy();
                });
                return;
            }
            const answer = (status: number) => {
                const page = `<html><body><h1>${status}</h1></body></html>`;
                client.end(`HTTP/1.1 ${status} From The Proxy\r\nContent-Type: text/html\r\nContent-Length: ${page.length}\r\nConnection: close\r\n\r\n${page}`);
            };
            if (turn === '502 while sending') {
                // As a proxy does whose copy answered an upload at once and hung up on it: the proxy says 502 as
                // soon as it has the upload's first bytes, reads no more of it, and hangs up. Whether the file
                // has wholly gone by then is the machine's to say and not the proxy's: see `STILL_ON_ITS_WAY`.
                client.pause();
                answer(502);
                setTimeout(() => client.destroy(), 300);
                return;
            }
            if (turn === '429 cut short') {
                // The application's own refusal, with its answer cut short on the way: the whole file has
                // arrived, the status and the headers of a 429 go back, and the connection is reset before the
                // answer's end. The page has the application's word that nothing was taken, and no more.
                const refuse = () => {
                    client.write('HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 1\r\nContent-Length: 200\r\nConnection: close\r\n\r\n{"error":');
                    setTimeout(() => client.resetAndDestroy(), 300);
                };
                if (arrived >= length) return refuse();
                client.on('data', (more: Buffer) => {
                    arrived += more.length;
                    if (arrived >= length) refuse();
                });
                return;
            }
            if (typeof turn === 'number') {
                // As a proxy does that has lost the copy behind it: the body is read, and the answer is its own.
                if (arrived >= length) return answer(turn);
                client.on('data', (more: Buffer) => {
                    arrived += more.length;
                    if (arrived >= length) answer(turn);
                });
                return;
            }
            if (upload) handedOn += 1;
            const kept = lines.filter((line) => !/^connection:/i.test(line));
            const copy = net.connect(Number(application.port), application.hostname);
            copy.on('error', () => client.destroy());
            const waits = typeof turn === 'object' && 'until' in turn ? turn : undefined;
            if (waits?.handsOn === 'nothing') copy.cork();
            copy.write(`${kept.join('\r\n')}\r\nConnection: close\r\n\r\n`);
            copy.write(head.subarray(end + 4));
            if (waits) {
                client.pause();
                void waits.until.then(() => {
                    copy.uncork();
                    client.pipe(copy);
                });
            } else client.pipe(copy);
            if (upload) {
                copy.once('data', (answered: Buffer) => {
                    if (answered.subarray(0, 12).toString('latin1') === 'HTTP/1.1 201') taken += 1;
                });
            }
            if (turn === 'taken, then 502') {
                // The application has the whole upload, and answers it. The browser gets a proxy's word in the
                // answer's place: what a proxy says for a copy that took a file and was gone before it answered.
                copy.resume();
                copy.on('end', () => answer(502));
            } else if (typeof turn === 'object' && 'takenThenLost' in turn) {
                // The application has the whole upload and has answered it. Nothing of the answer goes on, and
                // the connection is reset: what a browser sees of a copy that took a file and was gone.
                copy.once('data', () => setTimeout(() => client.resetAndDestroy(), turn.takenThenLost));
            } else {
                copy.pipe(client);
            }
        };
        client.on('data', decide);
        client.on('close', () => {
            if (!decided) head = Buffer.alloc(0);
        });
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const { port } = server.address() as net.AddressInfo;

    return {
        origin: `http://127.0.0.1:${port}`,
        uploads: () => uploads,
        handedOn: () => handedOn,
        taken: () => taken,
        close: () => {
            for (const client of open) client.destroy();
            return new Promise<void>((resolve) => server.close(() => resolve()));
        },
    };
}

/**
 * A file of which a part is certainly still on its way when a proxy that has stopped reading answers or hangs
 * up: the largest the scans take.
 *
 * A browser says a file is sent once the machine has taken its last byte, and a machine takes bytes in for a
 * connection whose far side reads nothing: into the sender's buffer and the receiver's. How many is the
 * machine's to say. On the Mac these tests were written on, a file of 3,000,000 bytes was taken whole in 40 of 380
 * tries and one of 4 MB in none of 420; on a server with Linux 7, whose sender's buffer alone grows to 4 MB, one of
 * 4 MB was taken whole in Chromium in 4 of 25. The page then rightly sends nothing again. So it is several times
 * that. A machine that takes this file in whole fails these tests the same way, and that says nothing against the
 * page.
 */
const STILL_ON_ITS_WAY = LARGEST;

/** The upload screen of the scans, reached through the test's own proxy. */
async function throughFront(page: Page, proxy: Front) {
    await signIn(page, 'admin@example.test', proxy.origin);
    await page.goto(`${proxy.origin}/admin/scans/new`);
    await expect(page.getByText('Drop files to upload')).toBeVisible();
}

test('a connection cut while the file is being sent ends the line with the word to look, and nothing is sent again', async ({ page, baseURL }) => {
    test.setTimeout(90_000);
    // Nothing of this file was taken, and the page can't know that: see the next test.
    const proxy = await front(baseURL!, ['cut while sending']);
    try {
        await throughFront(page, proxy);
        const name = `cut-while-sending-${run}-${test.info().project.name}.bin`;
        await drop(page, name, STILL_ON_ITS_WAY);
        const line = page.locator('.admin-uploads li').first();
        await expect(line).toContainText(LOOK, { timeout: 60_000 });
        await expect(line.locator('progress')).toHaveCount(0);
        expect([proxy.uploads(), proxy.handedOn()]).toEqual([1, 0]);
        // The person looks, and drops it again: a file like any other.
        await drop(page, name, STILL_ON_ITS_WAY);
        await expect(page.locator('.admin-uploads li').nth(1)).toContainText('Uploaded', { timeout: 30_000 });
        expect([proxy.uploads(), proxy.handedOn(), proxy.taken()]).toEqual([2, 1, 1]);
    } finally {
        await proxy.close();
    }
});

test('a file the application took is sent once, however soon the connection is lost after it and whatever its size', async ({ page, baseURL }) => {
    test.setTimeout(240_000);
    // The application has the whole file and has answered 201, and the connection is lost with nothing of its
    // answer sent on: at once, a moment later, and half a second later. What a page has last heard of how far a
    // file had gone can be 50 ms old in Firefox, which says it no more often than that and says nothing more
    // once the connection is lost. A page that sent a file again when it had not heard that all of it was sent
    // had this one taken six times. (On a connection it had used before, Chromium and Firefox send such a request
    // again by themselves, and no page has a say in that. This proxy carries one request on each connection.)
    await signIn(page);
    for (const after of [0, 30, 500]) {
        for (const bytes of [1000, 60_000, 3_000_000]) {
            const proxy = await front(baseURL!, Array.from({ length: 7 }, () => ({ takenThenLost: after })));
            try {
                await page.goto(`${proxy.origin}/admin/scans/new`);
                await expect(page.getByText('Drop files to upload')).toBeVisible();
                await drop(page, `taken-then-lost-${after}-${bytes}-${run}-${test.info().project.name}.bin`, bytes);
                const line = page.locator('.admin-uploads li');
                await expect(line).toContainText(LOOK, { timeout: 60_000 });
                await expect(line.locator('progress')).toHaveCount(0);
                // The line has ended, so nothing more is sent of it.
                expect([proxy.uploads(), proxy.handedOn(), proxy.taken()]).toEqual([1, 1, 1]);
            } finally {
                await proxy.close();
            }
        }
    }
});

test('a proxy\'s 502 that comes while the file is still being sent is tried again, and its 503 and 504 are not', async ({ page, baseURL }) => {
    test.setTimeout(120_000);
    // 502 is a proxy's word for a copy that hung up on it, as a copy does on an upload it turns away: at once,
    // while the file is still on its way. Nothing of such a file was kept.
    const proxy = await front(baseURL!, ['502 while sending', '502 while sending']);
    try {
        await throughFront(page, proxy);
        const seen = uploadsOf(page);
        const name = `after-502-${run}-${test.info().project.name}.bin`;
        await drop(page, name, STILL_ON_ITS_WAY);
        const line = page.locator('.admin-uploads li');
        await expect(line).toHaveCount(1);
        await expect(line.locator('progress')).toHaveCount(0, { timeout: 60_000 });
        if (losesAnEarlyAnswer() && seen.at(-1)?.startsWith('failed')) {
            // The page was told of a lost connection and of no answer, which is what it is told of a copy that took
            // a file and went away, too.
            await expect(line).toContainText(LOOK);
            expect([proxy.uploads(), proxy.handedOn()]).toEqual([seen.length, 0]);
        } else {
            await expect(line).toContainText('Uploaded');
            expect(seen).toEqual(['502', '502', '201']);
            expect([proxy.uploads(), proxy.handedOn(), proxy.taken()]).toEqual([3, 1, 1]);
        }
    } finally {
        await proxy.close();
    }
    // 503 is also the application's own answer to an upload whose handler ran out of time, and 504 a proxy's
    // for a copy that is still at work: what was sent may have been taken, so the page sends nothing again.
    for (const status of [503, 504] as const) {
        const other = await front(baseURL!, [status]);
        try {
            await page.goto(`${other.origin}/admin/scans/new`);
            await expect(page.getByText('Drop files to upload')).toBeVisible();
            await drop(page, `after-${status}-${run}.bin`, 3_000_000);
            const line = page.locator('.admin-uploads li');
            await expect(line).toContainText("The site can't answer just now. Look whether this file is there before you send it again.", {
                timeout: 30_000,
            });
            await page.waitForTimeout(3000);
            expect(other.uploads()).toBe(1);
            expect(other.handedOn()).toBe(0);
        } finally {
            await other.close();
        }
    }
});

test('a refusal whose answer is cut short after its status is believed: the file is sent again', async ({ page, baseURL }) => {
    test.setTimeout(90_000);
    // A lost connection is not tried again, since the file may have been taken. But here the application's own
    // word had arrived first, a 429, which says that nothing was taken: the page notes a refusal's status as it
    // arrives, and goes by it.
    const proxy = await front(baseURL!, ['429 cut short', '429 cut short']);
    try {
        await throughFront(page, proxy);
        await drop(page, `cut-short-${run}-${test.info().project.name}.bin`, 1000);
        await expect(page.locator('.admin-uploads li')).toContainText('Uploaded', { timeout: 60_000 });
        // Two tries were refused by the proxy in the application's name, and the third was handed on and taken.
        expect([proxy.uploads(), proxy.handedOn(), proxy.taken()]).toEqual([3, 1, 1]);
    } finally {
        await proxy.close();
    }
});

test('a file the application took is not sent again when a proxy then answers 502, whatever its size, and the line says to look', async ({ page, baseURL }) => {
    test.setTimeout(180_000);
    // The application takes the file and answers 201, and a proxy says 502 in its place, every time it is asked:
    // as when a copy is replaced, or dies, between taking a file and answering. A page that sent the file again
    // would have it taken again, up to six times.
    await signIn(page);
    for (const bytes of [1000, 60_000, 3_000_000]) {
        const proxy = await front(baseURL!, Array.from({ length: 7 }, () => 'taken, then 502' as const));
        try {
            // The session is the one signed in above: a cookie is the host's, whatever the port.
            await page.goto(`${proxy.origin}/admin/scans/new`);
            await expect(page.getByText('Drop files to upload')).toBeVisible();
            await drop(page, `taken-then-502-${bytes}-${run}-${test.info().project.name}.bin`, bytes);
            const line = page.locator('.admin-uploads li');
            await expect(line).toContainText(LOOK, { timeout: 60_000 });
            await expect(line.locator('progress')).toHaveCount(0);
            // The line has ended, so the page sends nothing more of it. The file reached the application once,
            // and the application took it once.
            expect([proxy.uploads(), proxy.handedOn(), proxy.taken()]).toEqual([1, 1, 1]);
            // And a file dropped after it is sent on its own, once: nothing of the first is still on its way.
            await drop(page, `behind-it-${bytes}-${run}-${test.info().project.name}.bin`, 1000);
            await expect(page.locator('.admin-uploads li').nth(1)).toContainText(LOOK, { timeout: 30_000 });
            expect([proxy.uploads(), proxy.handedOn(), proxy.taken()]).toEqual([2, 2, 2]);
        } finally {
            await proxy.close();
        }
    }
});

/** The password this test gives Dev for a while. It exists only in the throwaway database. */
const THEIRS = 'dev-only-password-2';

test('someone who sets a new password in another tab while a file is being sent stays signed in', async ({ browser, baseURL }) => {
    // Once each way, so that Dev has the usual password again at the end.
    for (const [handsOn, now, next] of [['its beginning', PASSWORD, THEIRS], ['nothing', THEIRS, PASSWORD]] as const) {
        let isDone = () => undefined as void;
        const until = new Promise<void>((resolve) => (isDone = resolve));
        const proxy = await front(baseURL!, [{ until, handsOn }]);
        const context = await browser.newContext();
        try {
            const sends = await context.newPage();
            await signIn(sends, 'dev@example.test', proxy.origin, now);
            await sends.goto(`${proxy.origin}/admin/scans/new`);
            await expect(sends.getByText('Drop files to upload')).toBeVisible();
            await drop(sends, `new-password-${run}-${test.info().project.name}.bin`, 3_000_000);
            await expect.poll(() => proxy.uploads()).toBe(1);

            const other = await context.newPage();
            await other.goto(`${proxy.origin}/admin/profile`);
            await other.locator('#field-current_password').fill(now);
            await other.locator('#field-password').fill(next);
            await other.getByRole('button', { name: 'Update Profile' }).click();
            await expect(other.getByRole('status')).toHaveText('Profile updated.');
            isDone();

            // The file was sent by a session that is over, so it is refused, and the line ends with that. It says nothing
            // that isn't so: they are signed in, and may upload it.
            const lines = sends.locator('.admin-uploads li');
            await expect(lines.locator('progress')).toHaveCount(0, { timeout: 60_000 });
            expect([proxy.handedOn(), proxy.taken()]).toEqual([1, 0]);
            if (!(losesAnEarlyAnswer() && (await lines.textContent())?.includes(LOOK))) await expect(lines).toContainText(TURNED_AWAY);
            await drop(sends, `once-more-${run}-${test.info().project.name}.bin`, 1000);
            await expect(lines.nth(1)).toContainText('Uploaded');
            expect([proxy.handedOn(), proxy.taken()]).toEqual([2, 1]);
            // The browser has the session of the new password all the same, in both tabs.
            for (const tab of [other, sends]) {
                await tab.goto(`${proxy.origin}/admin/profile`);
                await expect(tab.getByRole('heading', { name: 'Edit Profile', level: 1 })).toBeVisible();
            }
        } finally {
            isDone();
            await context.close();
            await proxy.close();
        }
    }
});

test('a file that a code is asked for meanwhile is not kept, and goes once the code was typed', async ({ browser, baseURL }) => {
    let isDone = () => undefined as void;
    const until = new Promise<void>((resolve) => (isDone = resolve));
    const proxy = await front(baseURL!, [{ until, handsOn: 'its beginning' }]);
    const [here, elsewhere] = [await browser.newContext(), await browser.newContext()];
    const word = async (page: Page, word: string) => {
        const section = page.getByRole('region', { name: 'Watchword' });
        await section.getByLabel('Watchword', { exact: true }).fill(word);
        await section.getByRole('button', { name: 'Set watchword' }).click();
        await expect(section.getByRole('status')).toContainText('Your watchword is set.');
    };
    const noWord = async (page: Page) => {
        const section = page.getByRole('region', { name: 'Watchword' });
        page.once('dialog', (dialog) => void dialog.accept());
        await section.getByRole('button', { name: 'Remove' }).click();
        await section.getByLabel('Your password').fill(PASSWORD);
        await section.getByRole('button', { name: 'Confirm' }).click();
        await expect(section.getByRole('status')).toHaveText('The watchword was removed.');
    };
    const typed = async (page: Page, word: string) => {
        await page.getByLabel('Code').fill(word);
        await page.getByRole('button', { name: 'Verify' }).click();
        await expect(page.locator('#adminmenu')).toBeVisible();
    };
    const theirs = await elsewhere.newPage();
    try {
        const sends = await here.newPage();
        await signIn(sends, 'dev@example.test', proxy.origin);
        await sends.goto(`${proxy.origin}/admin/profile`);
        await word(sends, 'marmalade');
        await sends.goto(`${proxy.origin}/admin/scans/new`);
        await expect(sends.getByText('Drop files to upload')).toBeVisible();
        await drop(sends, `code-${run}.bin`, 3_000_000);
        await expect.poll(() => proxy.uploads()).toBe(1);

        // Another word, set in another browser: this one is asked for it from now on.
        await theirs.goto(`${baseURL}/admin/login`);
        await theirs.getByLabel('Email Address').fill('dev@example.test');
        await theirs.getByLabel('Password').fill(PASSWORD);
        await theirs.getByRole('button', { name: 'Log In' }).click();
        await typed(theirs, 'marmalade');
        await theirs.goto(`${baseURL}/admin/profile`);
        await noWord(theirs);
        await word(theirs, 'gooseberry');
        isDone();
        const lines = sends.locator('.admin-uploads li');
        await expect(lines).toContainText(TURNED_AWAY, { timeout: 60_000 });
        expect([proxy.handedOn(), proxy.taken()]).toEqual([1, 0]);

        // They do as it says.
        const tab = await here.newPage();
        await tab.goto(`${proxy.origin}/admin`);
        await expect(tab).toHaveURL(`${proxy.origin}/admin/login/code`);
        await typed(tab, 'gooseberry');
        await drop(sends, `code-${run}.bin`, 1000);
        await expect(lines.nth(1)).toContainText('Uploaded');
        expect([proxy.handedOn(), proxy.taken()]).toEqual([2, 1]);
    } finally {
        isDone();
        await noWord(theirs);
        await Promise.all([here.close(), elsewhere.close()]);
        await proxy.close();
    }
});

test('someone who may add no files any more is told so at the first one', async ({ page, browser, browserName }) => {
    const [name, email] = [`Ivo ${browserName}-${run}`, `ivo-${browserName}-${run}@example.test`];
    await signIn(page);
    await page.goto('/admin/users/new');
    await page.getByLabel('Name').fill(name);
    await page.getByLabel('Email').fill(email);
    await page.locator('#field-password').fill(PASSWORD);
    await page.locator('#field-role').selectOption('administrator');
    await page.getByRole('button', { name: 'Add User' }).click();
    await expect(page.getByRole('status')).toHaveText('User added.');
    const becomes = async (role: string, but = '') => {
        await page.goto(`/admin/users?s=${email}`);
        await page.getByRole('link', { name }).first().click();
        await page.locator('#field-role').selectOption(role);
        await page.getByRole('button', { name: 'Update User' }).click();
        await expect(page.getByRole('status')).toHaveText(`User updated.${but}`);
    };

    const context = await browser.newContext();
    try {
        const sends = await context.newPage();
        await signIn(sends, email);
        await sends.goto('/admin/files/new');
        await expect(sends.getByText('Drop files to upload')).toBeVisible();
        const said = sends.locator('.admin-uploads .admin-said');

        await becomes('subscriber');
        await drop(sends, 'one.pdf', 1000);
        await expect(said.nth(0)).toHaveText('Sorry, you are not allowed to upload files.');
        // Whoever isn't let in at all is no more to the page than somebody whose session has ended.
        await becomes('_none', " Without a role they can't sign in to the admin.");
        await drop(sends, 'two.pdf', 1000);
        await expect(said.nth(1)).toHaveText(TURNED_AWAY);
    } finally {
        await context.close();
    }
});
