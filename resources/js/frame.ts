// A page of a package's own HTML, in the admin's frame: see `framed` in page.rs.
//
// This file is built on its own, as dist/frame.js, and only such a page fetches it. It puts the HTML into its place with
// the page's own stylesheets, and calls the page's own scripts: all of them files of this site, which the server names.
// The content security policy holds the HTML itself to nothing that runs.
import type { Own } from './leaving';

interface Page {
    html: string;
    styles?: string[];
    scripts?: string[];
    /** The page's address, as the admin's router has it. */
    url: string;
    /** The one of `leaving.ts`. Built into this file, it would be a second one that nobody asks. */
    keepsWords(has: boolean, page?: Own): void;
}

/** What a script of the page's is given beside the page. */
interface Given {
    /** To be told when the script begins to hold something that would be lost with the page, and when that is over. */
    unsaved(has: boolean): void;
}

/** What a script of the page's may hand back, to be called when the page is left. */
type Leaves = () => void;
type Script = { default?: (page: HTMLElement, given: Given) => Leaves | void };

/** How long the page waits for its stylesheets, in milliseconds. One that is later still counts from then on. */
const WAITS = 3000;

/** For how long after a form was sent the browser leaves because of it, in milliseconds. It does so at once. */
const SENDS = 1000;

/** Adds a stylesheet, and waits until it counts, or can't be had: the page isn't seen without it first. */
function styled(href: string): [HTMLLinkElement, Promise<unknown>] {
    const link = document.createElement('link');
    link.rel = 'stylesheet';
    link.href = href;
    const ready = new Promise((done) => {
        link.addEventListener('load', done);
        link.addEventListener('error', done);
        setTimeout(done, WAITS);
    });
    document.head.append(link);

    return [link, ready];
}

/** One script that fails doesn't keep the others from the page: the browser's console says why. */
function attempt<T>(what: () => T): T | undefined {
    try {
        return what();
    } catch (error) {
        console.error(error);
    }
}

const madeOf = ({ html, styles, scripts }: Page) => JSON.stringify([html, styles, scripts]);

/** Where a browser tells of each step, also of one that a script made without a word to the router. An older one has none. */
const { navigation } = window as { navigation?: EventTarget };
type Step = Event & { from: { url: string } };

/** An address without what stands behind the `#`. */
const pageOf = (url: string) => new URL(url, location.href).href.split('#')[0];

/** Whether the browser leaves this page for a form that was sent. */
function leadsOut({ defaultPrevented, submitter, target }: SubmitEvent) {
    const says = (what: string) => submitter?.getAttribute(`form${what}`) ?? (target as HTMLFormElement).getAttribute(what) ?? '';

    return !defaultPrevented && !/^dialog$/i.test(says('method')) && /^(_self|_parent|_top)?$/i.test(says('target'));
}

export function framed(host: HTMLElement, first: Page) {
    let isGone = false;
    let shown = first;
    let styles: HTMLLinkElement[] = [];
    let leaves: Leaves[] = [];
    /** The form that was sent last, and when. */
    let sent: { event: SubmitEvent; at: number } | undefined;
    /** Where the browser was before its last step, and what the router has it keep of the place it is at. */
    let from: string | undefined;
    let kept: unknown = history.state;

    const own: Own = {
        steps(event) {
            const isOwn = pageOf(location.href) === pageOf(shown.url);
            if (isOwn && (event.state || !isSecureContext)) {
                event.stopImmediatePropagation();
                // The router only notes the place. With what it remembers of it, it would draw the page anew.
                if (isSecureContext) dispatchEvent(new PopStateEvent('popstate'));
                const at = event.state?.documentScrollPosition;
                if (at) setTimeout(() => scrollTo(at.left, at.top));
            }

            return isOwn;
        },
        place: () => (from ? { url: from } : undefined),
        sends() {
            const form = sent;
            // That was for this once: the page may go on standing, where a file is what comes, say.
            sent = undefined;

            return form !== undefined && performance.now() - form.at < SENDS && leadsOut(form.event);
        },
    };
    host.addEventListener('submit', (event) => void (sent = { event, at: performance.now() }));
    const follows = (event: Event) => {
        from = (event as Step).from.url;
        if (history.state) kept = history.state;
        // Firefox forgets it when a link to the same place is followed again, and a step back from another page would lead nowhere.
        else if (kept && from === location.href) history.replaceState(kept, '');
    };
    navigation?.addEventListener('currententrychange', follows);

    const leave = () => {
        for (const one of leaves) attempt(one);
        for (const style of styles) style.remove();
        leaves = [];
        styles = [];
        host.replaceChildren();
    };
    const show = async (page: Page) => {
        shown = page;
        const isOver = () => isGone || shown !== page;
        /** The scripts that hold something. Each has a word of its own. */
        const holds = new Set<unknown>();
        const tells = () => page.keepsWords(holds.size > 0, own);
        tells();
        const added = (page.styles ?? []).map(styled);
        styles = added.map(([link]) => link);
        // The scripts are on their way meanwhile. One that can't be had leaves the page as it is.
        const scripts = (page.scripts ?? []).map((src) =>
            (import(/* @vite-ignore */ src) as Promise<Script>).catch((error: unknown) => void console.error(error)),
        );
        await Promise.all(added.map(([, ready]) => ready));
        if (isOver()) return;
        host.innerHTML = page.html;
        for (const script of scripts) {
            const run = (await script)?.default;
            if (isOver()) return;
            const unsaved = (has: boolean) => {
                // One that says it once its page was left would hold the page after it.
                if (isOver()) return;
                holds[has ? 'add' : 'delete'](script);
                tells();
            };
            const left = run && attempt(() => run(host, { unsaved }));
            if (typeof left === 'function') leaves.push(left);
        }
    };
    void show(first);

    return {
        /** Another such page was opened from this one. One that is just the same stays as it stands, with what was typed. */
        update(page: Page) {
            if (madeOf(page) === madeOf(shown)) return;
            leave();
            void show(page);
        },
        destroy() {
            isGone = true;
            leave();
            navigation?.removeEventListener('currententrychange', follows);
            shown.keepsWords(false);
        },
    };
}
