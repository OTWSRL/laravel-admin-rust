import { router } from '@inertiajs/react';
import type { SharedProps } from './types';

/**
 * A page that shows more to whoever typed their password lately says for how many seconds that counts (`confirm.rs`,
 * `is_typed`). After that the server holds it back, and the browser may not have it either: neither on the page that
 * was left open nor behind Back, where the page would be drawn from the browser's own history without asking.
 */
const UNTIL = 'admin-typed-until';

/** How often it is looked at, in milliseconds: a timer stands still while the machine sleeps, and the clock doesn't. */
const EVERY = 5_000;

let ticking = 0;
let isShown = false;

/** Forgets the pages when their time is over. A step back asks the server from then on. */
function forget() {
    const until = Number(sessionStorage.getItem(UNTIL));
    if (until && Date.now() < until) return;
    clearInterval(ticking);
    ticking = 0;
    if (!until) return;
    sessionStorage.removeItem(UNTIL);
    router.clearHistory();
    if (isShown) location.reload();
}

function shown({ detail: { page } }: { detail: { page: { props: object } } }) {
    const { typed } = page.props as SharedProps;
    isShown = typed !== undefined;
    if (typed === undefined) return;
    // A page out of the history says how long it had then, so an earlier end stays.
    const until = Date.now() + typed * 1_000;
    if (!(Number(sessionStorage.getItem(UNTIL) ?? until) < until)) sessionStorage.setItem(UNTIL, String(until));
    ticking ||= window.setInterval(forget, EVERY);
}

/** Is called before the pages are drawn, and before anything else listens to a step back. */
export function forgetWhatNeedsAPassword() {
    if (sessionStorage.getItem(UNTIL)) ticking = window.setInterval(forget, EVERY);
    forget();
    window.addEventListener('popstate', forget, true);
    document.addEventListener('visibilitychange', forget);
    // The first is said of the first page and of those out of the history, the second of all the server sends.
    router.on('navigate', shown);
    router.on('beforeUpdate', shown);
}
