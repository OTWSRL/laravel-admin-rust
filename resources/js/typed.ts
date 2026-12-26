import { router } from '@inertiajs/react';
import { useSyncExternalStore } from 'react';
import { SHOWS_MORE } from './sure';
import type { SharedProps } from './types';

/**
 * A page that shows more to whoever typed their password lately says for how many seconds that counts (`confirm.rs`,
 * `is_typed`). After that the server holds it back, and the browser may not have it either: neither on the page that
 * was left open nor behind Back, where the page would be drawn from the browser's own history without asking. It ends
 * in every tab when somebody signs out in one of them.
 *
 * When it ends, this tab has a time here, until then.
 */
const UNTIL = 'admin-typed-until';

/** When somebody signed out in this browser. The other tabs hear when it is written. */
const OUT = 'admin-signed-out';

/** How often it is looked at, in milliseconds. */
const EVERY = 5_000;

/** A browser may keep nothing, or be full. Then a tab knows its time for as long as its page stands. */
function attempt<T>(what: () => T): T | null {
    try {
        return what();
    } catch {
        return null;
    }
}
const kept = () => attempt(() => sessionStorage.getItem(UNTIL));

let ticking = 0;
/** The same by the time this page has stood: whoever sets the machine's clock back doesn't move it. It may stand still
 * while the machine sleeps, and the clock doesn't. */
let ends = Infinity;

type Data = SharedProps & Record<string, unknown>;
let shows: Data | undefined;

/** Whether somebody typed something into a form of the page that isn't saved. */
let hasWords = false;
export const keepsWords = (has: boolean) => void (hasWords = has);

/** Whether what the page shows more is taken away while its form stands. */
let isBare = false;
const drawn = new Set<() => void>();
function bare(is: boolean) {
    if (is === isBare) return;
    isBare = is;
    for (const draw of drawn) draw();
}

/** Whether a page leaves away everything but its form: its time is over, and the server hasn't said what stands there now. */
export const useBare = () =>
    useSyncExternalStore(
        (draw) => {
            drawn.add(draw);
            return () => drawn.delete(draw);
        },
        () => isBare,
    );

/** Leaves nothing on the page, and asks for it again. The server may take its time, or say nothing at all. */
function wipe() {
    document.body.replaceChildren();
    window.location.reload();
}

/** What the page's forms show. */
const forms = ({ values, fields, adding, options }: Data) => JSON.stringify([values, fields, adding, options]);

/** Has everything but the forms drawn again, for somebody whose words would be gone with the page. */
function drawAgain(before: string) {
    bare(true);
    router.reload({
        onSuccess: ({ props }) => {
            // A form that showed more as well can't stay either.
            if (forms(props as unknown as Data) !== before) wipe();
        },
    });
}

/** Ends it. A step back asks the server from then on. */
function end(isSomebodyGone: boolean) {
    clearInterval(ticking);
    ticking = 0;
    if (ends === Infinity) return;
    ends = Infinity;
    attempt(() => sessionStorage.removeItem(UNTIL));
    router.clearHistory();
    if (!shows) return;
    if (hasWords && !isSomebodyGone) drawAgain(forms(shows));
    else wipe();
}

function look() {
    if (Date.now() >= Number(kept() ?? Infinity) || performance.now() >= ends) end(false);
}

/** To be called when somebody has signed out. */
export const signedOut = () => attempt(() => localStorage.setItem(OUT, String(Date.now())));

function shown({ detail: { page } }: { detail: { page: { component: string; props: object } } }) {
    const props = page.props as Data;
    const { typed } = props;
    // Nobody is signed in where this page is shown, however that came.
    if (page.component === 'Login') signedOut();
    shows = typed === undefined ? undefined : props;
    document.documentElement.toggleAttribute(SHOWS_MORE, typed !== undefined);
    if (typed === undefined) return;
    // The server says it with each page, so an earlier end stays.
    const left = typed * 1_000;
    const until = Date.now() + left;
    ends = Math.min(ends, performance.now() + left);
    if (!(Number(kept() ?? until) < until)) attempt(() => sessionStorage.setItem(UNTIL, String(until)));
    ticking ||= window.setInterval(look, EVERY);
}

/** Is called before the pages are drawn, and before anything else listens to a step back. */
export function forgetWhatNeedsAPassword() {
    const until = kept();
    if (until !== null) {
        // What this place in the history remembers may be such a page.
        window.history.replaceState(null, '');
        ends = performance.now() + Number(until) - Date.now();
        ticking = window.setInterval(look, EVERY);
        look();
    }
    window.addEventListener(
        'popstate',
        (event) => {
            // A step to another part of the same page has nothing with it.
            if (event.state === null || ends === Infinity) return;
            event.stopImmediatePropagation();
            window.location.reload();
        },
        true,
    );
    document.addEventListener('visibilitychange', look);
    // A page that some browsers kept whole while another site was looked at. It heard nothing meanwhile.
    window.addEventListener('pageshow', ({ persisted }) => {
        if (persisted && ends !== Infinity) wipe();
    });
    window.addEventListener('storage', ({ key }) => {
        if (key === OUT) end(true);
    });
    document.addEventListener('input', ({ target }) => {
        if ((target as Element).closest('form[data-words]')) hasWords = true;
    });
    // The first is said of the first page and of those out of the history, the second of all the server sends.
    router.on('navigate', () => keepsWords(false));
    router.on('navigate', shown);
    router.on('beforeUpdate', shown);
    // What the server says of the page now is drawn.
    router.on('success', () => bare(false));
    router.on('error', () => bare(false));
}
