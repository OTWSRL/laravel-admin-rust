import { expect, type Page } from '@playwright/test';

/** What a page still does on its own once it is there, waited for by a test that it would come in the way of. */

/**
 * Waits until the notes' editor of a door sign's form stands, for a test of something else that does what comes after.
 * What is below it doesn't move when it comes: on-site.spec.ts holds that.
 */
export async function editorStands(page: Page) {
    await expect(page.getByRole('button', { name: /^\d+ words?$/ })).toBeVisible();
}
