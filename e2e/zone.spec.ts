import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';
import { PASSWORD } from '../playwright.config';

/** The site's time zone is Rome's (e2e/serve.sh). Whoever looks at it here sits in Tokyo, a day ahead of it at times. */
test.use({ timezoneId: 'Asia/Tokyo' });

async function signIn(page: Page) {
    await page.goto('/admin');
    await page.getByLabel('Email Address').fill('admin@example.test');
    await page.getByLabel('Password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Log In' }).click();
    await expect(page.getByRole('heading', { name: 'Dashboard', level: 1 })).toBeVisible();
}

/** A zone, a time typed there, and the moment that the server reads it as: tests/time_zone.rs has it read these. */
const TABLE = JSON.parse(readFileSync('tests/clock-changes.json', 'utf8')) as [string, string, string][];

test('a typed date lies ahead until the moment the server reads it as, also on the days when the clocks change', async ({ page }) => {
    await signIn(page);
    const date = page.getByLabel('Publish on');
    const main = page.locator('#publishing-action button');
    const asked: string[] = [];
    let zone = '';
    await page.route('**/admin/notes/new', async (route) => {
        const answer = await route.fetch();
        const body = await answer.text();
        expect(body).toMatch(/Europe\\?\/Rome/);
        await route.fulfill({ response: answer, body: body.replace(/Europe\\?\/Rome/g, zone) });
    });
    for (zone of new Set(TABLE.map(([name]) => name))) {
        await page.goto('/admin/notes/new');
        for (const [, typed, moment] of TABLE.filter(([name]) => name === zone)) {
            const says = async (at: number) => {
                await page.clock.setFixedTime(at);
                await date.fill('');
                await expect(main).toHaveText('Publish');
                await date.fill(typed);

                return main.textContent();
            };
            const at = Date.parse(moment);
            asked.push(`${typed} in ${zone}`);
            expect(await says(at - 1000), `${typed} in ${zone}, a second before it`).toBe('Schedule');
            expect(await says(at), `${typed} in ${zone}, at that moment`).toBe('Publish');
        }
    }
    expect(asked).toHaveLength(TABLE.length);
});

test('a zone that the browser doesn’t know leaves its own clock', async ({ page }) => {
    await signIn(page);
    await page.route('**/admin/notes/new', async (route) => {
        const answer = await route.fetch();
        await route.fulfill({ response: answer, body: (await answer.text()).replace(/Europe\\?\/Rome/g, 'Mars/Olympus') });
    });
    await page.goto('/admin/notes/new');
    const main = page.locator('#publishing-action button');
    // Nine in the morning in Tokyo is midnight in UTC.
    for (const [at, says] of [
        ['2026-06-01T00:00:00Z', 'Publish'],
        ['2026-05-31T23:59:00Z', 'Schedule'],
    ] as const) {
        await page.clock.setFixedTime(at);
        await page.getByLabel('Publish on').fill('');
        await page.getByLabel('Publish on').fill('2026-06-01T09:00');
        await expect(main).toHaveText(says);
    }
});

test('a draft was saved at the time that it is on the site', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await page.goto('/admin/signs/new');
    await page.getByRole('textbox', { name: 'Room' }).fill(`Zone ${Date.now().toString(36)}`);
    const inRome = (at: number) =>
        new Date(at)
            .toLocaleTimeString('en-US', { timeZone: 'Europe/Rome', hour: 'numeric', minute: '2-digit' })
            .replace(/\s/u, ' ')
            .toLowerCase();
    const before = Date.now();
    await page.clock.runFor(100);
    await page.clock.runFor(61_000);
    const said = page.locator('.autosave-message');
    await expect(said).toHaveText(/^Draft saved at/);
    expect([inRome(before), inRome(Date.now())].map((time) => `Draft saved at ${time}.`)).toContain(await said.textContent());
});
