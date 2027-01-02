// What the drawings of a package's data have in common: those of panels.ts, and a settings screen's. Each file that draws
// some of them has it built in.

import { element, own, type Drawn } from './drawn';

/** Whether this is dist/settings.js: see settings.ts. */
declare const WITH_ALL_FIELDS: boolean;

export interface Mounted<Options> {
    update?(options: Options): void;
    destroy(): void;
}

export interface Notice {
    kind: 'success' | 'error';
    message: string;
}

/** Sends a form as the admin's own pages send theirs, and shows the page it is answered with. */
export type Send = (method: 'post' | 'put', url: string, data: object, done: () => void) => void;

/** What a settings screen looks like. */
const FORMS = `
.panel-piece{display:block;outline:0}
.panel-choices{margin:0;padding:0;border:0}
.cms-admin .form-table fieldset.panel-choices label{display:block;margin:0 0 6px}
.form-table tr[hidden]{display:none!important}
`;

/** What the other drawings look like besides. */
const CARDS = `
.panel-section{max-width:800px}
.panel-section .notice{margin:10px 0}
.panel-row{display:flex;flex-wrap:wrap;align-items:center;gap:6px 12px}
.panel-row span{overflow-wrap:anywhere}
.panel-section .panel-ask{margin:16px 0;padding:12px 16px;border:1px solid #c3c4c7;background:#fff}
.panel-section .panel-ask p{margin:0 0 10px}
.panel-lines{max-height:480px;margin:12px 0;padding:12px 16px;border:1px solid #dcdcde;background:#fff;white-space:pre-wrap;overflow:auto;overflow-wrap:anywhere}
.panel-buttons{display:flex;flex-wrap:wrap;align-items:center;gap:8px 12px;margin:16px 0}
.panel-squares{display:block;width:220px;max-width:100%;height:auto;margin:12px 0;border:1px solid #dcdcde;background:#fff}
.panel-codes{display:grid;grid-template-columns:repeat(2,max-content);gap:6px 28px;margin:12px 0;padding:14px 18px;border:1px solid #dcdcde;background:#fff;list-style:none;font:14px/1.6 Consolas,Monaco,monospace;width:max-content;max-width:100%;box-sizing:border-box}
.panel-codes li{margin:0;user-select:all}
.cms-login .login-links form.login-plain .button-link{text-decoration:none}
.panel-warns svg{color:#d63638!important}
.at-a-glance li>*{display:inline-flex;align-items:center;gap:5px;overflow-wrap:anywhere}
.at-a-glance svg{flex:none}
.at-a-glance+.at-a-glance{margin-top:1em}
.dashboard-widgets{orphans:1;widows:1}
.dashboard-widgets .postbox{box-sizing:border-box}
.dashboard-widgets h3{margin:12px 0 4px;font-size:14px}
.cms-admin .dashboard-widgets .form-table{margin:0}
.cms-admin .dashboard-widgets .form-table th{width:clamp(140px,calc(2vw + 120px),200px);padding:4px 10px 4px 0;font-weight:400}
.cms-admin .dashboard-widgets .form-table td{padding:4px 0}
`;

/** To be called before a page is drawn. */
export function style() {
    const id = WITH_ALL_FIELDS ? 'admin-settings-style' : 'admin-panels-style';
    if (document.getElementById(id)) return;
    document.head.append(element('style', { id }, WITH_ALL_FIELDS ? FORMS : FORMS + CARDS));
}

/**
 * How many letters of what a card says are drawn at first, and how many more for each press of "Show more". A stranger may
 * have written them, and some letters hold a browser: one that no font has, a word of some thousand, words both ways. No list
 * of those is ever whole, and what each costs grows with how many there are.
 */
export const AT_ONCE = 3_000;

/** How many of each text are drawn whatever stands before it. How many texts a card has, a package says. */
export const ALWAYS = 200;

/** How many the card that is drawn may still draw. */
export const room = { left: AT_ONCE };

/** Where the first piece of `text` ends that is no longer than `most`: behind a line, or else a word, that ends in its second half. */
export function endOf(text: string, most: number): number {
    if (text.length <= most) return text.length;
    const half = text.slice(0, most);
    for (const between of ['\n', ' ']) {
        const end = half.lastIndexOf(between) + 1;
        if (end > most / 2) return end;
    }

    // Between the two halves of one letter it ends nowhere.
    return /[\ud800-\udbff]$/.test(half) ? most - 1 : most;
}

/** A text that somebody else may have written, for a place on the page: as it is, or its beginning with a button for more. */
export function written(text: string, card = room): (Node | string)[] {
    const end = endOf(text, Math.max(card.left, ALWAYS));
    card.left -= end;
    if (end === text.length) return [text];

    // Each piece is laid out by itself, or the time for it would be that of all of them.
    const piece = (from: number, to: number) => element('span', { class: 'panel-piece', tabindex: '-1' }, text.slice(from, to));
    let shown = end;
    const more = element('button', { type: 'button', class: 'button button-small' }, 'Show more');
    more.addEventListener('click', () => {
        const next = piece(shown, (shown += endOf(text.slice(shown), AT_ONCE)));
        more.before(next);
        if (shown < text.length) return;
        more.remove();
        next.focus({ preventScroll: true });
    });

    return [piece(0, end), more];
}

export function notice({ kind, message }: Notice): HTMLElement {
    return element(
        'div',
        { class: `notice notice-${kind} inline`, role: kind === 'error' ? 'alert' : 'status' },
        // The answer to a press says why, whatever stands in the card under it.
        element('p', {}, ...written(message, { left: AT_ONCE })),
    );
}

/** Says what is wrong at the fields it is about, and hands back what is about none of them. */
export function say(fields: Map<string, Drawn>, errors: Record<string, string>): string {
    let first: Drawn | undefined;
    for (const [key, field] of fields) {
        const problem = own(errors, key);
        field.says(problem);
        if (problem !== '') first ??= field;
    }
    first?.focus();

    return Object.entries(errors)
        .filter(([key]) => !fields.has(key))
        .map(([, problem]) => problem)
        .join(' ');
}

export const table = (...rows: HTMLElement[]) =>
    element('table', { class: 'form-table', role: 'presentation' }, element('tbody', {}, ...rows));
