import { expect, type Page } from '@playwright/test';

/**
 * The next save of the form at `form` is refused, and `theirs` is made before the form is drawn again. The answer's way back
 * is gone here and not in the browser, since a redirect that a browser follows can't be held.
 */
export async function savedMeanwhile(page: Page, form: string, theirs: () => Promise<unknown>) {
    let saves = 0;
    await page.route(form, async (route) => {
        const asked = route.request();
        if (asked.method() !== 'PUT' || saves++ > 0) return route.continue();
        const refusal = await route.fetch({ maxRedirects: 0 });
        expect(refusal.status()).toBe(303);
        await theirs();
        const headers = {
            'X-Inertia': 'true',
            'X-Inertia-Version': asked.headers()['x-inertia-version'] ?? '',
            'X-Requested-With': 'XMLHttpRequest',
        };
        await route.fulfill({ response: await page.request.get(asked.url(), { headers }) });
    });

    return () => saves;
}
