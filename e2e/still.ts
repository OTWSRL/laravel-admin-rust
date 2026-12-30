import { expect, type Page } from '@playwright/test';

/** What a page still does on its own once it is there, waited for by a test that it would come in the way of. */

/**
 * Waits until the notes' editor of a door sign's form stands. The page is shorter before that: whatever is below the
 * editor moves down, also from under a mouse that is being pressed, and the click is then the form's.
 */
export async function editorStands(page: Page) {
    await expect(page.getByRole('button', { name: /^\d+ words?$/ })).toBeVisible();
}
