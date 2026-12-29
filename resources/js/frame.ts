// A page of a package's own HTML, in the admin's frame: see `framed` in page.rs.
//
// This file is built on its own, as dist/frame.js, and only such a page fetches it. It puts the HTML into its place with
// the page's own stylesheets, and calls the page's own scripts: all of them files of this site, which the server names.
// The content security policy holds the HTML itself to nothing that runs.

interface Page {
    html: string;
    styles?: string[];
    scripts?: string[];
}

/** What a script of the page's may hand back, to be called when the page is left. */
type Leaves = () => void;
type Script = { default?: (page: HTMLElement) => Leaves | void };

/** How long the page waits for its stylesheets, in milliseconds. One that is later still counts from then on. */
const WAITS = 3000;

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

export function framed(host: HTMLElement, first: Page) {
    let isGone = false;
    let shown = first;
    let styles: HTMLLinkElement[] = [];
    let leaves: Leaves[] = [];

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
            const left = run && attempt(() => run(host));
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
        },
    };
}
