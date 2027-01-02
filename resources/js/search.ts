// What a search box that looks for choices goes by, on a form (pages/Edit.tsx) and on a settings screen
// (settings-fields.ts). The server's side of it is `searched` in resource.rs.

/** How long the box waits after the last key before it asks, in milliseconds. */
export const SEARCH_WAIT = 250;
/** The longest text the box takes, and the most choices that are shown: the server's own two limits. */
export const SEARCH_MAX = 100;
const CHOICES_MAX = 100;

/** A choice: its value and its name. */
export type Choice = [string, string];

/** The choices in what a server answered, or null when that isn't shaped as choices. */
export function choicesOf(options: unknown): Choice[] | null {
    const pair = (one: unknown): one is Choice =>
        Array.isArray(one) && one.length === 2 && typeof one[0] === 'string' && typeof one[1] === 'string';

    return Array.isArray(options) && options.every(pair) ? options.slice(0, CHOICES_MAX) : null;
}

/** What is said under the box of what it found. */
export function saidOf(choices: Choice[] | null): string {
    if (choices === null) return 'The search could not be run. Reload the page and try again.';
    if (choices.length === 0) return 'Nothing found.';

    return choices.length >= CHOICES_MAX ? `The first ${CHOICES_MAX} found. Type more to narrow them.` : `${choices.length} found.`;
}
