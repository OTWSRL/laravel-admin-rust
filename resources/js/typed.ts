import { router } from '@inertiajs/react';
import { useSyncExternalStore } from 'react';
import { hasWords, letsGo } from './leaving';
import { BARE, DRAWS_AGAIN, PRESSED, PRESSES, SHOWS_MORE, TOLD, TYPED } from './sure';

/**
 * A page that shows more to whoever typed their password lately says for how many seconds that counts (`confirm.rs`,
 * `is_typed`), and so does a card that is drawn again by a press. After that the server holds it back, and the browser
 * may not have it either: neither on the page that was left open nor behind Back, where the page would be drawn from
 * the browser's own history without asking. It ends in every tab when somebody signs out in one of them.
 *
 * When it ends, this tab has a time here, until then.
 */
const UNTIL = 'admin-typed-until';

/** When somebody signed out in this browser, and what the tabs tell one another of it. */
const OUT = 'admin-signed-out';
/** When that was last. A clock that was set back since says nothing. */
function lastOut() {
    const out = Math.max(heard, Number(attempt(() => localStorage.getItem(OUT))));

    return out > Date.now() ? 0 : out;
}

/** Whether it was after the page was asked for. None can have a page loaded for ever: each sign-out counts once in a tab. */
function isOutSince() {
    const out = lastOut();
    if (asked >= out || attempt(() => sessionStorage.getItem(OUT)) === String(out)) return false;
    attempt(() => sessionStorage.setItem(OUT, String(out)));

    return true;
}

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
const tabs = attempt(() => new BroadcastChannel(OUT));
let heard = 0;

let ticking = 0;
/** The same by the time this page has stood: whoever sets the machine's clock back doesn't move it. It may stand still
 * while the machine sleeps, and the clock doesn't. */
let ends = Infinity;

interface Shown {
    component: string;
    url: string;
    props: object;
    version: string | null;
}
/** The page, and when it was asked for. The browser's own word for the latter falls behind the clock by every sleep. */
let page: Shown | undefined;
let asked = Date.now() - performance.now();

/** Whether a press drew what the page shows more. The page's own answers say nothing of that, and take it from nobody. */
let isByPress = false;

/** Whether somebody typed something into a form that a file drew. */
let hasOthers = false;

/** Whether what the page shows more is taken away while its form stands. */
const isBare = () => document.documentElement.hasAttribute(DRAWS_AGAIN);
const drawn = new Set<() => void>();
function bare(is: boolean) {
    document.documentElement.toggleAttribute(DRAWS_AGAIN, is);
    for (const draw of drawn) draw();
    document.dispatchEvent(new Event(BARE));
}

/** Whether a page leaves away everything but its form: its time is over, and the server hasn't said what stands there now. */
export const useBare = () =>
    useSyncExternalStore((draw) => {
        drawn.add(draw);
        return () => drawn.delete(draw);
    }, isBare);

/**
 * Leaves nothing on the page, and asks for it again. The server may take its time, or say nothing at all. A press on its
 * way is waited for, half a minute at most: it may be done, and a page that is gone hears of nothing.
 */
function wipe() {
    letsGo();
    document.body.replaceChildren();
    if (document.documentElement.hasAttribute(PRESSES)) document.addEventListener(PRESSED, () => window.location.reload(), { once: true });
    else window.location.reload();
}

/** Whether a screen drawn by a file is another form now than it was. Cards are none. */
function isAnotherForm(before: Shown, now: Shown) {
    const was = before.props as { draw?: string; options?: object };

    return was.draw !== 'sections' && JSON.stringify(was.options) !== JSON.stringify((now.props as typeof was).options);
}

/** What a page has beside its form, and all that a screen drawn by a file is made of. */
const AGAIN = ['rows', 'shown', 'card', 'sections', 'options', 'typed'];

/** The path of an address of this site. */
const pathOf = (url: string) => new URL(url, window.location.href).pathname;

/** Whether an answer sends whoever asked away: to sign in, or because the page isn't for them. */
function sendsAway({ headers, redirected, status, url }: Response) {
    const elsewhere = headers.get('X-Inertia-Location') ?? (redirected ? url : window.location.href);

    return status === 401 || status === 403 || pathOf(elsewhere) !== window.location.pathname;
}

/** Who the page is for, when it says so. */
const personOf = ({ props }: Shown) => (props as { admin?: { user: { name: string } | null } }).admin?.user?.name;

/**
 * Has everything but the form drawn again, for somebody whose words would be gone with the page. It is no visit of
 * Inertia's: that would put whatever is answered in the page's place, an error as well.
 */
async function drawAgain(before: Shown): Promise<void> {
    bare(true);
    asked = Date.now();
    const headers = {
        'X-Inertia': 'true',
        'X-Inertia-Version': before.version ?? '',
        'X-Inertia-Partial-Component': before.component,
        'X-Inertia-Partial-Data': ['admin', ...AGAIN].join(),
    };
    let isSentAway = false;
    const now = await fetch(window.location.href, { headers })
        .then((answer) => {
            isSentAway = sendsAway(answer);

            return answer.json() as Promise<Shown>;
        })
        .catch(() => undefined);
    // The page was left meanwhile.
    if (page !== before) return;
    // Nobody is signed in any more, or somebody who may not see it: the words weren't theirs.
    if (isSentAway) return wipe();
    // Nobody knows what stands there now: its form stays, and no more than that.
    if (!now) return;
    if (isOutSince()) return drawAgain(before);
    // Somebody else is signed in. Or a settings screen isn't what it was: all of it is one form.
    if (('admin' in now.props && personOf(now) !== personOf(before)) || isAnotherForm(before, now)) return wipe();
    if (now.component !== before.component) return;
    // Cards remember what is typed into them, and where.
    document.dispatchEvent(new Event(BARE));
    isByPress = false;
    const again = Object.fromEntries(Object.entries(now.props).filter(([name]) => AGAIN.includes(name)));
    // Nobody is told of a change that is made here. It may show more once more: the password was typed again elsewhere.
    shown({ detail: { page: { ...before, props: { ...before.props, typed: undefined, ...again } } } });
    router.replace({ props: ({ typed: _, ...rest }) => ({ ...rest, ...again }), preserveScroll: true, preserveState: true, onFinish: () => bare(false) });
}

/** Ends it. A step back asks the server from then on. */
function end() {
    clearInterval(ticking);
    ticking = 0;
    if (ends !== Infinity) isOver((page) => void drawAgain(page));
}

/** Takes away what the page shows more, and `goesOn` where somebody's words would be gone with it. */
function isOver(goesOn: (page: Shown) => void) {
    ends = Infinity;
    attempt(() => sessionStorage.removeItem(UNTIL));
    router.clearHistory();
    if (!document.documentElement.hasAttribute(SHOWS_MORE)) return;
    if (page && (hasWords() || hasOthers)) goesOn(page);
    else wipe();
}

/**
 * To be called when a change was told that nobody is let in. What lies behind Back was drawn for somebody who was, and is asked
 * for anew. The form stays with its words and nothing beside it, so there is nothing left to take away when another tab says
 * that it shows the sign-in page.
 */
export const nobodyIsLetIn = () => isOver(() => bare(true));

function look() {
    if (Date.now() >= Number(kept() ?? Infinity) || performance.now() >= ends) end();
}

/** To be called when somebody has signed out, or tried to. */
export function signedOut() {
    attempt(() => localStorage.setItem(OUT, String(Date.now())));
    tabs?.postMessage(OUT);
}

/** The page shows more, for so many seconds. */
function counts(seconds: number) {
    document.documentElement.setAttribute(SHOWS_MORE, '');
    // Said again, an earlier end stays.
    const left = seconds * 1_000;
    const until = Date.now() + left;
    ends = Math.min(ends, performance.now() + left);
    if (!(Number(kept() ?? until) < until)) attempt(() => sessionStorage.setItem(UNTIL, String(until)));
    ticking ||= window.setInterval(look, EVERY);
}

function shown({ detail }: { detail: { page: Shown } }) {
    // The same page again keeps what was typed into its cards, and what a press drew there: a form that was refused, say.
    // The page of another record doesn't.
    if (page?.component !== detail.page.component || pathOf(page.url) !== pathOf(detail.page.url)) isByPress = hasOthers = false;
    page = detail.page;
    // Nobody is signed in where this page is shown, however that came.
    if (page.component === 'Login') {
        signedOut();
        attempt(() => sessionStorage.removeItem(TOLD));
    }
    if (!isByPress) document.documentElement.removeAttribute(SHOWS_MORE);
    const { typed } = page.props as { typed?: number };
    if (typed === undefined) return;
    // It may have been on its way when somebody signed out.
    if (isOutSince()) return wipe();
    counts(typed);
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
    // The browser may keep a document whole and put it back as it was, and it heard nothing meanwhile.
    window.addEventListener('pageshow', ({ persisted }) => {
        if (persisted) wipe();
    });
    document.addEventListener('visibilitychange', look);
    tabs?.addEventListener('message', () => {
        heard = Date.now();
        end();
    });
    document.addEventListener(TYPED, (event) => {
        const { typed, sent } = (event as CustomEvent<{ typed: number; sent: number }>).detail;
        if (lastOut() > sent) return wipe();
        isByPress = true;
        counts(typed);
    });
    document.addEventListener('input', ({ target }) => {
        if ((target as Element).closest('form[data-words]')) hasOthers = true;
    });
    router.on('start', () => void (asked = Date.now()));
    // The first is said of the first page and of those out of the history, the second of all the server sends.
    router.on('navigate', shown);
    router.on('beforeUpdate', shown);
    // What the server says of the page now is drawn.
    router.on('success', () => bare(false));
    router.on('error', () => bare(false));
}
