// The screen that compares two versions of a record and restores one, as WordPress's Revisions screen does.
//
// This file is built on its own, as dist/revisions.js, and only that screen fetches it. The page hands it an element
// and which versions there are. The words of a version are fetched when it is looked at, and are drawn as text: none
// of them is ever read as HTML, whoever wrote them. Who may read a version, and what may be restored, are the
// server's to judge.

import { compared, drawn, type DiffRow, type Piece } from './diff';

interface Offered {
    id: string;
    by: string | null;
    at: number | null;
    said: string;
}

interface Words {
    values: Record<string, string>;
    /** What the button that restores this version sends, so that no other words are restored than were shown. */
    mark: string;
}

interface Options {
    at: string;
    edit: string;
    texts: [string, string][];
    versions: Offered[];
    open: string | null;
    older: string | null;
    newest: boolean;
    seen: string;
    restores: boolean;
    send(method: 'post' | 'put', url: string, data: Record<string, string>, done: () => void): void;
}

/** The versions that are no number: the record as it is, and one's own autosave. */
const CURRENT = 'current';
const AUTOSAVE = 'autosave';
/** How many versions' words are kept at once: each may be half a million characters. */
const REMEMBERED = 10;
/** How long the slider rests before the version under it is fetched, in milliseconds. */
const RESTS = 120;

const FAILED = 'An error occurred while loading the comparison. Please refresh the page and try again.';

const STYLE = `
.compare-back{margin:4px 0 16px}
.compare-controls{padding:12px 15px;background:#fff;box-shadow:0 1px 3px rgba(0,0,0,.1)}
.compare-mode{margin:0 0 10px;text-align:right}
.compare-steps{display:flex;align-items:center;gap:15px}
.compare-sliders{flex:1;min-width:0}
.compare-sliders label{display:flex;align-items:center;gap:8px}
.compare-sliders input{flex:1;min-width:0;width:100%;margin:6px 0;accent-color:var(--wp-highlight,#2271b1)}
.compare-sliders strong{min-width:48px}
.compare-meta{display:flex;align-items:center;gap:8px;min-height:32px;margin-top:10px}
.compare-meta strong{min-width:48px}
.compare-meta .button{margin-left:auto}
.compare-who b{font-weight:600}
.compare-who.is-autosave{color:#b32d2e}
.compare-date{color:#646970}
.compare-diff{margin-top:20px;padding:15px;background:#fff;box-shadow:0 1px 3px rgba(0,0,0,.1);overflow-x:auto}
.compare-diff[aria-busy=true] table{opacity:.5}
.compare-diff h2{margin:0 0 8px}
.compare-diff table+h2{margin-top:24px}
.compare-diff table{width:100%;table-layout:fixed;border-collapse:collapse}
.compare-diff td{position:relative;width:50%;padding:.5em .5em .5em 2em;vertical-align:top;font:14px/1.57 Consolas,Monaco,monospace;white-space:pre-wrap;overflow-wrap:anywhere}
.compare-diff td.is-gone{background:#fcf0f1}
.compare-diff td.is-new{background:#edfaef}
.compare-diff td.is-gone::before,.compare-diff td.is-new::before{position:absolute;left:.7em;font-weight:700}
.compare-diff td.is-gone::before{content:"\\2212";color:#b32d2e}
.compare-diff td.is-new::before{content:"+";color:#006312}
.compare-diff del,.compare-diff ins{text-decoration:none}
.compare-diff del{background:#ffabaf}
.compare-diff ins{background:#68de7c}
.compare-diff .is-skipped{color:#646970;font-style:italic;text-align:center}
@media (max-width:782px){.compare-steps{flex-wrap:wrap}.compare-sliders{order:3;flex-basis:100%}.compare-meta{flex-wrap:wrap}}
`;

function style() {
    if (document.getElementById('admin-compare-style')) return;
    const sheet = document.createElement('style');
    sheet.id = 'admin-compare-style';
    sheet.textContent = STYLE;
    document.head.append(sheet);
}

/** An element, with everything in it as text or as elements made here. */
function element<K extends keyof HTMLElementTagNameMap>(
    tag: K,
    attributes: Record<string, string> = {},
    ...children: (Node | string)[]
): HTMLElementTagNameMap[K] {
    const made = document.createElement(tag);
    for (const [name, value] of Object.entries(attributes)) made.setAttribute(name, value);
    made.append(...children);

    return made;
}

const unseen = (text: string) => element('span', { class: 'screen-reader-text' }, text);

/** "3 days ago", as far as a day is the measure of it. */
function ago(at: number): string {
    const past = Math.max(0, Date.now() / 1000 - at);
    const [size, unit] = (
        [
            [31_536_000, 'year'],
            [2_592_000, 'month'],
            [604_800, 'week'],
            [86_400, 'day'],
            [3600, 'hour'],
            [60, 'minute'],
        ] as const
    ).find(([size]) => past >= size) ?? [1, 'second'];

    return new Intl.RelativeTimeFormat('en', { numeric: 'always' }).format(-Math.floor(past / size), unit);
}

const kindOf = (version: Offered) =>
    version.id === AUTOSAVE ? 'Autosave' : version.id === CURRENT ? 'Current Revision' : 'Revision';

function card(version: Offered): HTMLElement {
    const who = element('span', { class: version.id === AUTOSAVE ? 'compare-who is-autosave' : 'compare-who' });
    who.append(`${kindOf(version)} by `, element('b', {}, version.by ?? '—'), ' ');
    if (version.at !== null) who.append(ago(version.at), ' ');
    if (version.said) who.append(element('span', { class: 'compare-date' }, `(${version.said})`));

    return who;
}

function pieces(line: Piece[], tag: 'del' | 'ins'): (Node | string)[] {
    return line.map(({ text, marked }) => (marked ? element(tag, {}, drawn(text)) : drawn(text)));
}

function row(shown: DiffRow): HTMLTableRowElement {
    if (shown.kind === 'skipped')
        return element(
            'tr',
            {},
            element('td', { colspan: '2', class: 'is-skipped' }, `${shown.count.toLocaleString('en')} lines are the same`),
        );
    if (shown.kind === 'same')
        return element(
            'tr',
            {},
            element('td', {}, unseen('Unchanged: '), drawn(shown.text)),
            element('td', {}, unseen('Unchanged: '), drawn(shown.text)),
        );
    const { before, after } = shown;

    return element(
        'tr',
        {},
        before ? element('td', { class: 'is-gone' }, unseen('Deleted: '), ...pieces(before, 'del')) : element('td'),
        after ? element('td', { class: 'is-new' }, unseen('Added: '), ...pieces(after, 'ins')) : element('td'),
    );
}

export function compare(host: HTMLElement, first: Options) {
    style();
    let options = first;
    let drawing = draw(host, options);
    const told = ({ at, versions, open, seen }: Options) => JSON.stringify([at, versions, open, seen]);

    return {
        // The page is drawn again when it was loaded again, after a restore that was refused, and not when only
        // something round it changed.
        update(next: Options) {
            const anew = told(next) !== told(options);
            options = next;
            if (!anew) return;
            drawing.destroy();
            drawing = draw(host, options);
        },
        destroy() {
            drawing.destroy();
        },
    };
}

function draw(host: HTMLElement, options: Options) {
    const { versions } = options;
    const last = versions.length - 1;
    const back = element('p', { class: 'compare-back' }, element('a', { href: options.edit }, '← Go to editor'));
    if (versions.length < 2) {
        host.replaceChildren(back, element('p', {}, 'There is no other version to compare this one with.'));
        return { destroy: () => host.replaceChildren() };
    }

    const now = versions.findIndex(({ id }) => id === CURRENT);
    const asked = versions.findIndex(({ id }) => id === options.open);
    let to = asked > 0 ? asked : options.newest ? now : now - 1;
    if (to < 1) to = 1;
    let from = to - 1;
    let gone = false;

    const words = new Map<string, Promise<Words>>();
    const fetched = (id: string): Promise<Words> => {
        const known = words.get(id);
        // The one that was looked at last goes last.
        words.delete(id);
        const asking =
            known ??
            fetch(`${options.at}/${encodeURIComponent(id)}`, {
                credentials: 'same-origin',
                headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
            }).then((answer) => {
                if (!answer.ok) throw new Error(String(answer.status));
                return answer.json() as Promise<Words>;
            });
        words.set(id, asking);
        // What failed is asked for again the next time.
        if (!known) asking.catch(() => words.delete(id));
        for (const oldest of words.keys()) {
            if (words.size <= REMEMBERED) break;
            words.delete(oldest);
        }

        return asking;
    };

    const both = element('input', { type: 'checkbox' });
    const previous = element('button', { type: 'button', class: 'button' }, 'Previous');
    const next = element('button', { type: 'button', class: 'button' }, 'Next');
    const slider = (label: string) => {
        const input = element('input', {
            type: 'range',
            min: '0',
            max: String(last),
            step: '1',
            'aria-label': label,
            'aria-describedby': 'compare-help',
        });
        return input;
    };
    const [left, right] = [slider('Compare from'), slider('Select a revision')];
    const [leftLabel, rightLabel] = [element('strong', {}, 'From:'), element('strong', {}, 'To:')];
    const leftRow = element('label', {}, leftLabel, left);
    const rightRow = element('label', {}, rightLabel, right);
    const [leftMeta, rightMeta] = [element('div', { class: 'compare-meta' }), element('div', { class: 'compare-meta' })];
    const restore = element('button', { type: 'button', class: 'button button-primary' });
    const diff = element('div', { class: 'compare-diff' });
    const controls = element(
        'div',
        { class: 'compare-controls' },
        element('p', { class: 'compare-mode' }, element('label', {}, both, ' Compare any two revisions')),
        element('div', { class: 'compare-steps' }, previous, element('div', { class: 'compare-sliders' }, leftRow, rightRow), next),
        element('p', { id: 'compare-help', class: 'screen-reader-text' }, 'Change revision by using the left and right arrow keys'),
        leftMeta,
        rightMeta,
    );
    const pages = element('p', {});
    if (options.older) pages.append(element('a', { href: options.older }, 'Older revisions'));
    if (!options.newest) pages.append(options.older ? ' · ' : '', element('a', { href: options.at }, 'Newest revisions'));
    host.replaceChildren(back, controls, diff, pages);

    // Each comparison has a number: only the newest one's answer is drawn, whenever the others arrive.
    let turn = 0;
    let waiting: number | undefined;
    let mark: string | null = null;
    const place = () => {
        const two = both.checked;
        leftRow.hidden = !two;
        leftMeta.hidden = !two;
        rightLabel.hidden = !two;
        leftRow.style.display = two ? '' : 'none';
        leftMeta.style.display = two ? '' : 'none';
        previous.style.visibility = two ? 'hidden' : '';
        next.style.visibility = two ? 'hidden' : '';
        previous.disabled = to <= 1;
        next.disabled = to >= last;
        right.setAttribute('aria-label', two ? 'Compare to' : 'Select a revision');
        for (const [input, at] of [
            [left, from],
            [right, to],
        ] as const) {
            input.value = String(at);
            const version = versions[at]!;
            input.setAttribute('aria-valuetext', `${kindOf(version)} by ${version.by ?? '—'}, ${version.said}`);
        }
        leftMeta.replaceChildren(element('strong', {}, 'From:'), card(versions[from]!));
        const chosen = versions[to]!;
        restore.textContent = chosen.id === AUTOSAVE ? 'Restore This Autosave' : 'Restore This Revision';
        restore.disabled = true;
        rightMeta.replaceChildren(...(two ? [element('strong', {}, 'To:')] : []), card(chosen), restore);
    };
    const show = async () => {
        const mine = ++turn;
        const [before, after] = [versions[from]!, versions[to]!];
        mark = null;
        diff.setAttribute('aria-busy', 'true');
        try {
            const [was, is] = await Promise.all([fetched(before.id), fetched(after.id)]);
            if (gone || mine !== turn) return;
            diff.replaceChildren(...tables(was.values, is.values));
            mark = is.mark;
            restore.disabled = after.id === CURRENT || !options.restores;
        } catch {
            if (gone || mine !== turn) return;
            diff.replaceChildren(element('p', { class: 'field-error', role: 'alert' }, FAILED));
        }
        diff.removeAttribute('aria-busy');
    };
    const tables = (was: Record<string, string>, is: Record<string, string>): Node[] => {
        const shown = options.texts.flatMap(([key, label], index) => {
            const found = compared(was[key] ?? '', is[key] ?? '');
            // The first, the record's title, says what is looked at also where it is the same.
            if (!found.differs && index > 0) return [];
            const table = element('table', {}, element('tbody', {}, ...found.rows.map(row)));
            const rest = found.more > 0 ? [element('p', {}, `${found.more.toLocaleString('en')} more rows are not shown.`)] : [];
            return [element('h2', {}, label), table, ...rest];
        });
        const same = options.texts.every(([key]) => (was[key] ?? '') === (is[key] ?? ''));

        return same ? [...shown, element('p', {}, 'These two versions say the same.')] : shown;
    };
    const go = (nextFrom: number, nextTo: number, soon: number) => {
        [from, to] = [nextFrom, nextTo];
        place();
        window.clearTimeout(waiting);
        waiting = window.setTimeout(() => void show(), soon);
    };

    both.addEventListener('change', () => go(to - 1, to, 0));
    previous.addEventListener('click', () => {
        if (to > 1) go(to - 2, to - 1, 0);
    });
    next.addEventListener('click', () => {
        if (to < last) go(to, to + 1, 0);
    });
    right.addEventListener('input', () => {
        const at = Math.max(1, Number(right.value));
        go(both.checked ? Math.min(from, at - 1) : at - 1, at, RESTS);
    });
    left.addEventListener('input', () => {
        const at = Math.min(last - 1, Number(left.value));
        go(at, Math.max(to, at + 1), RESTS);
    });
    restore.addEventListener('click', () => {
        const chosen = versions[to]!;
        if (mark === null) return;
        restore.disabled = true;
        options.send('post', `${options.at}/${encodeURIComponent(chosen.id)}/restore`, { seen: options.seen, mark }, () => {
            if (!gone) restore.disabled = false;
        });
    });
    go(from, to, 0);

    return {
        destroy() {
            gone = true;
            window.clearTimeout(waiting);
            host.replaceChildren();
        },
    };
}
