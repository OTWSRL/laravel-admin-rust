import { expect, type Page } from '@playwright/test';

/**
 * Presses a form's button and waits until the form has the answer: the save's own, and the page it leads to, drawn. Until then
 * the form still holds words that aren't saved, and asks whoever leaves it. A notice may be the one of the save before.
 */
export async function save(page: Page, name: string) {
    const button = page.getByRole('button', { name });
    const answered = page.waitForResponse((response) => ['POST', 'PUT'].includes(response.request().method()));
    await button.click();
    await answered;
    // It takes no press while the form is on its way, and may be another one or none at all after it.
    await expect(button.and(page.locator(':disabled'))).toHaveCount(0);
}
