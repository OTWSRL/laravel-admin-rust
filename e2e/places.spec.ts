import { expect, request, test, type Page } from '@playwright/test';
import net from 'node:net';
import { PASSWORD } from '../playwright.config';

/**
 * What a person sees when their upload finds no place among the uploads on their way, against the application
 * itself: the places are really taken, by uploads this test sends and holds back, and every answer the page gets
 * is the application's own. A browser that is still sending a file reads no answer, so the application answers
 * such an upload once its body has gone by; whether a browser then shows the answer is what is asked here, in
 * each engine (see playwright.config.ts for running Firefox and WebKit).
 */

async function signIn(page: Page, email = 'admin@example.test') {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill(email);
    await page.getByLabel('Password').fill(PASSWORD);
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

/** Drops a file of `bytes` on the upload box. It is made in the page: three megabytes are not carried there. */
async function drop(page: Page, name: string, bytes: number) {
    await page.evaluate(
        ({ name, bytes }) => {
            const carried = new DataTransfer();
            carried.items.add(new File([new Uint8Array(bytes).fill(0x61)], name, { type: 'application/octet-stream' }));
            document
                .querySelector('.admin-drop')
                ?.dispatchEvent(new DragEvent('drop', { dataTransfer: carried, bubbles: true, cancelable: true }));
        },
        { name, bytes },
    );
}

test('a file of three megabytes that finds no place is sent again by the page, and taken once a place is free', async ({ page, baseURL }) => {
    test.setTimeout(120_000);
    await signIn(page);
    await page.goto('/admin/scans/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await expect(page.getByText('Maximum upload file size: 4 MB.')).toBeVisible();
    const seen = uploadsOf(page);

    const held = await takeEveryPlace(baseURL!);
    try {
        await drop(page, `waits-${run}.bin`, 3_000_000);
        const line = page.locator('.admin-uploads li');
        await expect(line).toHaveCount(1);
        // The application's own answer reaches the page, and the page goes on: the line keeps its bar.
        await expect.poll(() => seen[0], { timeout: 30_000 }).toBe('429');
        await expect(line.locator('progress')).toHaveCount(1);
        // The others' uploads end, and the next try is taken.
        for (const one of held) one.finish();
        for (const one of held) expect(await one.answered).toBe(201);
        await expect(line).toContainText('Uploaded', { timeout: 40_000 });
        await expect(line.locator('progress')).toHaveCount(0);
        expect(seen.at(-1)).toBe('201');
        // Every answer on the way was the application's "come back", and none was a lost connection.
        expect(seen.slice(0, -1).every((answer) => answer === '429')).toBe(true);
    } finally {
        for (const one of held) one.close();
    }
});

test('a file that keeps finding no place is given up after six tries, each answered by the application, and the line says so', async ({ page, baseURL }) => {
    test.setTimeout(150_000);
    await signIn(page);
    await page.goto('/admin/scans/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    const seen = uploadsOf(page);

    const held = await takeEveryPlace(baseURL!);
    try {
        await drop(page, `never-${run}.bin`, 3_000_000);
        const line = page.locator('.admin-uploads li');
        // The page waits 1, 2, 4, 8 and 16 seconds between its tries: half a minute and what six uploads take.
        await expect(line).toContainText('Too many uploads are on their way. Try this file again in a moment.', { timeout: 90_000 });
        await expect(line.locator('progress')).toHaveCount(0);
        expect(seen).toEqual(['429', '429', '429', '429', '429', '429']);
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

    await drop(page, `too-large-${run}.bin`, 4 * 1024 * 1024 + 1);
    const line = page.locator('.admin-uploads li');
    await expect(line).toContainText(`too-large-${run}.bin exceeds the maximum upload size for this site.`);
    // And one at the limit is sent, and taken.
    await drop(page, `at-the-limit-${run}.bin`, 4 * 1024 * 1024);
    await expect(page.locator('.admin-uploads li').nth(1)).toContainText('Uploaded', { timeout: 30_000 });
    expect(sent).toBe(1);
    expect(seen).toEqual(['201']);
});

test('someone who was signed out meanwhile drops a file of three megabytes, and the line ends with what happened', async ({ page }) => {
    test.setTimeout(60_000);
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
    // line ends, and says what the page knows: that the person is signed out, or that the connection was lost.
    await drop(page, `signed-out-${run}.bin`, 3_000_000);
    const line = page.locator('.admin-uploads li');
    await expect(line).toHaveCount(1);
    await expect(line.locator('progress')).toHaveCount(0, { timeout: 20_000 });
    await expect(line).toContainText(/You are signed out\. Sign in again, and upload the file again\.|The connection was lost\. Try again\./);
    expect(seen.every((answer) => answer === '401' || answer.startsWith('failed'))).toBe(true);
    // A file behind it is not left waiting on it: it is sent, and answered the same.
    await drop(page, `behind-it-${run}.bin`, 1000);
    await expect(page.locator('.admin-uploads li').nth(1).locator('progress')).toHaveCount(0, { timeout: 20_000 });
    await expect(page.locator('.admin-uploads li').nth(1)).toContainText('You are signed out.');
});
