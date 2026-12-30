import { expect, type Page } from '@playwright/test';

/** What a page still does on its own once it is there, waited for by a test that it would come in the way of. */

/**
 * Waits until the notes' editor of a door sign's form stands. The page is shorter before that: whatever is below the
 * editor moves down, also from under a mouse that is being pressed, and the click is then the form's.
 */
export async function editorStands(page: Page) {
    await expect(page.getByRole('button', { name: /^\d+ words?$/ })).toBeVisible();
}

/**
 * Does what leads to the Dashboard, and waits for its boxes, which are asked for behind it. Their answer sets the
 * session's cookie once more, also for a browser whose cookies a test has cleared meanwhile.
 */
export async function withBoxes(page: Page, goes: () => Promise<void>) {
    const answered = page.waitForResponse((answer) => new URL(answer.url()).pathname.endsWith('/dashboard.boxes'));
    await goes();
    await (await answered).finished();
}
