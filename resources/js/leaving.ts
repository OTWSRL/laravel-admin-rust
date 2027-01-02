import { router } from '@inertiajs/react';
import { sure } from './sure';

/** WordPress's words. For a page that the browser itself leaves, it has its own. */
const LOST = 'The changes you made will be lost if you navigate away from this page.';

/** Whether something is typed into a form of the page that isn't saved. */
let words = false;
/** Whether somebody said yes to it, and the page is on its way out. */
let goes = false;
/** Whether something is being sent. Its answer may be a page that the browser loads by itself. */
let sends = false;

/** What a page of a package's own HTML (`frame.ts`) knows better than the admin of the ways out of it. */
export interface Own {
    /** Takes a step between two places of the page itself, behind the `#`, and says whether it was one. */
    steps(event: PopStateEvent): boolean;
    /** Where the page was before a step led out of it, where that is known. */
    place(): { url: string } | undefined;
    /** Whether the browser leaves for a form of the page that was sent. */
    sends(): boolean;
}
let own: Own | undefined;

export const hasWords = () => words;

function asks(event: Event) {
    if (!goes && !sends && !own?.sends()) event.preventDefault();
    // That was for this once: the page may go on standing, where a file is what comes, say.
    goes = sends = false;
}

/**
 * To be told by a form, and by `page` while one of a package's own HTML is shown. The browser is asked to wait only while there
 * are words: a page that does so may not be kept for a step back.
 */
export function keepsWords(has: boolean, page?: Own) {
    words = has;
    own = page;
    goes = false;
    window[has ? 'addEventListener' : 'removeEventListener']('beforeunload', asks);
}

/** Lets the page go without a question, for one that may not stand any longer. */
export const letsGo = () => keepsWords(false);

/** Does `then` where the page may be left: at once when there is nothing to lose, and else once whoever typed it says so. */
export function leaves(then: () => void) {
    if (!words || goes) then();
    else void sure(LOST).then((yes) => yes && then());
}

/** Asks before a form is left with words in it that aren't saved. It is called before anything else listens to a step back. */
export function asksBeforeLeaving() {
    router.on('before', ({ detail: { visit } }) => {
        // What the page sends keeps its form, or ends it on purpose.
        if (!words || goes || visit.method !== 'get') return;
        leaves(() => {
            goes = true;
            router.visit(visit.url, visit);
        });

        return false;
    });
    router.on('start', ({ detail: { visit } }) => void (sends = visit.method !== 'get'));
    for (const end of ['success', 'error', 'networkError', 'httpException'] as const) router.on(end, () => void (goes = sends = false));
    window.addEventListener(
        'popstate',
        (event) => {
            if (own?.steps(event) || !words || goes || event.state === null) return;
            event.stopImmediatePropagation();
            void sure(LOST).then((yes) => {
                if (yes) {
                    goes = true;
                    window.dispatchEvent(new PopStateEvent('popstate', { state: window.history.state }));
                }
                // The browser is at the other page's place already. The form's page is put on top of it, where it was.
                else router.push({ ...own?.place(), preserveState: true, preserveScroll: true });
            });
        },
        true,
    );
}
