// What packages add to the admin, drawn from what the server says of it: the page that asks for a code after the
// password, a package's sections on Profile and Edit User, its boxes on the Dashboard, and a settings screen.
//
// This file is built on its own, as dist/panels.js, and only the pages that show one of the four fetch it. It has no
// part of the admin's script in it and the admin's script has no part of it: the page hands it an element and what to
// show, as it hands the editor one.
//
// Nothing here is what keeps a site safe. Who may see what, whether a password or a code is right, and what a value
// may be are the server's to judge. Whatever a package says is drawn as text: none of it is ever read as HTML.

import { BARE, DRAWS_AGAIN, PRESSED, PRESSES, TOLD, TYPED, sure } from './sure';
import { token } from './token';
import type { FormField, When } from './types';
import { holds } from './when';

interface Mounted<Options> {
    update?(options: Options): void;
    destroy(): void;
}

interface Notice {
    kind: 'success' | 'error';
    message: string;
}

/** Sends a form as the admin's own pages send theirs, and shows the page it is answered with. */
type Send = (method: 'post' | 'put', url: string, data: object, done: () => void) => void;

const STYLE = `
.panel-section{max-width:800px}
.panel-section .notice{margin:10px 0}
.panel-row{display:flex;flex-wrap:wrap;align-items:center;gap:6px 12px}
.panel-row span{overflow-wrap:anywhere}
.panel-section .panel-ask{margin:16px 0;padding:12px 16px;border:1px solid #c3c4c7;background:#fff}
.panel-section .panel-ask p{margin:0 0 10px}
.panel-lines{max-height:480px;margin:12px 0;padding:12px 16px;border:1px solid #dcdcde;background:#fff;white-space:pre-wrap;overflow:auto;overflow-wrap:anywhere}
.panel-piece{display:block;outline:0}
.panel-buttons{display:flex;flex-wrap:wrap;align-items:center;gap:8px 12px;margin:16px 0}
.panel-squares{display:block;width:220px;max-width:100%;height:auto;margin:12px 0;border:1px solid #dcdcde;background:#fff}
.panel-codes{display:grid;grid-template-columns:repeat(2,max-content);gap:6px 28px;margin:12px 0;padding:14px 18px;border:1px solid #dcdcde;background:#fff;list-style:none;font:14px/1.6 Consolas,Monaco,monospace;width:max-content;max-width:100%;box-sizing:border-box}
.panel-codes li{margin:0;user-select:all}
.panel-choices{margin:0;padding:0;border:0}
.cms-admin .form-table fieldset.panel-choices label{display:block;margin:0 0 6px}
.cms-login .login-links form.login-plain .button-link{text-decoration:none}
.form-table tr[hidden]{display:none!important}
.panel-warns svg{color:#d63638!important}
.at-a-glance a{display:inline-flex;align-items:center;gap:5px;overflow-wrap:anywhere}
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
function style() {
    if (document.getElementById('admin-panels-style')) return;
    const sheet = document.createElement('style');
    sheet.id = 'admin-panels-style';
    sheet.textContent = STYLE;
    document.head.append(sheet);
}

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

/**
 * How many letters of what a card says are drawn at first, and how many more for each press of "Show more". A stranger may
 * have written them, and some letters hold a browser: one that no font has, a word of some thousand, words both ways. No list
 * of those is ever whole, and what each costs grows with how many there are.
 */
const AT_ONCE = 3_000;

/** How many of each text are drawn whatever stands before it. How many texts a card has, a package says. */
const ALWAYS = 200;

/** How many the card that is drawn may still draw. */
let room = { left: AT_ONCE };

/** Where the first piece of `text` ends that is no longer than `most`: behind a line, or else a word, that ends in its second half. */
function endOf(text: string, most: number): number {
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
function written(text: string, card = room): (Node | string)[] {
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

/** What is `Object`'s own under a key a package or a visitor chose is not the record's. */
const own = (record: Record<string, string>, key: string) => (Object.hasOwn(record, key) ? record[key]! : '');

function notice({ kind, message }: Notice): HTMLElement {
    return element(
        'div',
        { class: `notice notice-${kind} inline`, role: kind === 'error' ? 'alert' : 'status' },
        // The answer to a press says why, whatever stands in the card under it.
        element('p', {}, ...written(message, { left: AT_ONCE })),
    );
}

/** The key of a problem that belongs to a whole form and not to one field. */
const FORM = '_form';

/** A field as it is drawn: its row of a form table, what it holds, and a place for what is wrong with it. */
interface Drawn {
    row: HTMLElement;
    /** What it is filled in with, without its label and all that is said of it. */
    root: HTMLElement;
    /** Whether it holds a password, whose value is a JSON string. */
    secret: boolean;
    value(): string;
    says(problem: string): void;
    focus(): void;
    clear(): void;
}

/** One row of a form table: the label at the left, the control at the right. */
function line(label: Node | string, ...control: (Node | string)[]): HTMLElement {
    return element('tr', {}, element('th', { scope: 'row' }, label), element('td', {}, ...control));
}

/** The box, the boxes or the list a field is filled in with, and how to read and empty it. */
function control(field: FormField, id: string, value: string): { root: HTMLElement; value(): string; clear?(): void } {
    if (field.type === 'checkbox') {
        const box = element('input', { id, type: 'checkbox' });
        box.checked = value === '1';

        return { root: box, value: () => (box.checked ? '1' : '') };
    }
    if (field.type === 'checklist') {
        const ticked = new Set(value.split(','));
        const boxes = (field.options ?? []).map(([option, label]) => {
            const box = element('input', { type: 'checkbox', value: option });
            box.checked = ticked.has(option);
            box.disabled = field.disabled;

            return [box, element('label', {}, box, ` ${label}`)] as const;
        });
        const root = element('fieldset', { id, class: 'panel-choices', 'aria-label': field.label }, ...boxes.map(([, label]) => label));

        return { root, value: () => boxes.flatMap(([box]) => (box.checked ? [box.value] : [])).join(',') };
    }
    if (field.type === 'select') {
        const box = element('select', { id });
        const options = field.options ?? [];
        // It shows what is stored, also when that is a choice no more: never its first choice in that one's place.
        if (!field.required || value === '') box.append(element('option', { value: '' }, '—'));
        if (value !== '' && !options.some(([option]) => option === value)) box.append(element('option', { value }, value));
        box.append(...options.map(([option, label]) => element('option', { value: option }, label)));
        box.value = value;

        return { root: box, value: () => box.value };
    }
    if (field.type === 'textarea') {
        const box = element('textarea', { id, class: 'large-text', rows: '5', maxlength: String(field.max) });
        box.value = value;

        return { root: box, value: () => box.value };
    }
    const secret = field.type === 'password';
    const box = element('input', {
        id,
        class: 'regular-text',
        type: field.type === 'datetime' ? 'datetime-local' : field.type,
        maxlength: String(field.max),
        autocomplete: secret ? 'new-password' : 'off',
    });
    box.value = value;

    return {
        root: box,
        // A password goes as a JSON string, quotes included: the server trims every other string it reads.
        value: () => (secret && box.value ? JSON.stringify(box.value) : box.value),
        ...(secret && { clear: () => void (box.value = '') }),
    };
}

/** A control in its row, with its help under it and a place for what is wrong. */
function row(label: string, required: boolean, help: string | null, id: string, made: ReturnType<typeof control>): Drawn {
    const { root } = made;
    const wrong = element('p', { id: `${id}-error`, class: 'field-error', role: 'alert' });
    const under = help ? [element('p', { id: `${id}-help`, class: 'description' }, help)] : [];
    const several = root instanceof HTMLFieldSetElement;
    const name = element(several ? 'span' : 'label', several ? {} : { for: id }, label);
    if (required) name.append(' ', element('span', { class: 'description' }, '(required)'));
    const describe = (...ids: string[]) => {
        if (ids.length > 0) root.setAttribute('aria-describedby', ids.join(' '));
        else root.removeAttribute('aria-describedby');
    };
    const helps = under.map(({ id }) => id);
    describe(...helps);

    return {
        row: line(name, root, wrong, ...under),
        root,
        value: made.value,
        secret: Boolean(made.clear),
        clear: () => made.clear?.(),
        focus: () => (several ? root.querySelector('input') : root)?.focus(),
        says(problem) {
            wrong.textContent = problem;
            if (problem === '') {
                root.removeAttribute('aria-invalid');
                describe(...helps);
            } else {
                root.setAttribute('aria-invalid', 'true');
                describe(wrong.id, ...helps);
            }
        },
    };
}

function drawn(field: FormField, id: string, value: string): Drawn {
    const made = control(field, id, value);
    if (field.disabled) (made.root as HTMLInputElement).disabled = true;

    return row(field.label, field.required && !field.disabled, field.help, id, made);
}

/** Says what is wrong at the fields it is about, and hands back what is about none of them. */
function say(fields: Map<string, Drawn>, errors: Record<string, string>): string {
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

const table = (...rows: HTMLElement[]) =>
    element('table', { class: 'form-table', role: 'presentation' }, element('tbody', {}, ...rows));

// ── The page that asks for a code ──────────────────────────────────────────────────────────────────────────────────

interface Way {
    id: string;
    label: string;
    prompt: string;
    sends: boolean;
    numeric: boolean;
}

interface CodePage {
    name: string;
    logo?: string;
    root: string;
    title: string;
    errors: Record<string, string>;
    send: Send;
    action: string;
    ways: Way[];
    /** The way a code was last sent or typed for. */
    way: string | null;
    /** How many days "Don't ask again" is for, or 0. */
    days: number;
    back: string | null;
    said: Notice | null;
    /** The step's own words: under the form, or in its place when there is no way to pass now. */
    note: string | null;
}

/** The step after the password, in the frame of the sign-in page: the code, and the person's other ways to pass. */
export function code(host: HTMLElement, first: CodePage): Mounted<CodePage> {
    style();
    let options = first;
    /** What the person chose here, over what the server showed. */
    let chosen: string | null = null;
    let trusted = false;
    let busy = false;

    const send = (url: string, data: object) => {
        if (busy) return;
        busy = true;
        for (const button of host.querySelectorAll('button')) button.classList.add('disabled');
        options.send('post', url, data, () => {
            busy = false;
            for (const button of host.querySelectorAll('button')) button.classList.remove('disabled');
        });
    };
    const link = (label: string, press: () => void) => {
        const button = element('button', { type: 'button', class: 'button-link' }, label);
        button.addEventListener('click', press);

        return button;
    };

    /** The form for `way` with the person's other ways under it, and what gets the focus. */
    const asking = (way: Way): { parts: HTMLElement[]; first: HTMLElement } => {
        const { action, ways, days } = options;
        const sent = !way.sends || way.id === options.way;
        const ask = (id: string) => {
            chosen = null;
            send(`${action}/send`, { way: id });
        };

        const box = element('input', {
            id: 'verify-code',
            name: 'code',
            class: 'input',
            inputmode: way.numeric ? 'numeric' : 'text',
            autocomplete: 'one-time-code',
            autocapitalize: 'none',
            autocorrect: 'off',
            spellcheck: 'false',
            maxlength: '64',
            'aria-describedby': 'verify-prompt',
            required: '',
        });
        const trust = element('input', { type: 'checkbox', name: 'trust' });
        trust.checked = trusted;
        trust.addEventListener('change', () => (trusted = trust.checked));
        const prompt = element('p', { class: 'login-prompt', id: 'verify-prompt' }, sent ? way.prompt : `${way.label}: press the button, and a code is sent to you.`);
        const press = element('button', { type: 'submit', class: 'button button-primary' }, sent ? 'Verify' : 'Send a code');
        const form = element('form', {}, prompt);
        if (sent) {
            form.append(element('label', { for: 'verify-code' }, 'Code'), box);
            if (days > 0) {
                const said = ` Don’t ask again on this device for ${days} ${days === 1 ? 'day' : 'days'}`;
                form.append(element('p', { class: 'login-remember' }, element('label', {}, trust, said)));
            }
        }
        form.append(element('p', { class: 'login-submit' }, press));
        form.addEventListener('submit', (event) => {
            event.preventDefault();
            if (sent) send(action, { way: way.id, code: box.value, trust: trust.checked });
            else ask(way.id);
        });

        const parts: HTMLElement[] = [form];
        if (sent && way.sends) parts.push(element('p', { class: 'login-links' }, link('Send a new code', () => ask(way.id))));
        const others = ways.filter(({ id }) => id !== way.id);
        if (others.length > 0) {
            const choices = others.map((other) =>
                element(
                    'li',
                    {},
                    // One that sends asks the server. The others only change what is shown.
                    link(other.label, () => {
                        if (other.sends) return ask(other.id);
                        chosen = other.id;
                        options = { ...options, errors: {}, said: null };
                        draw();
                    }),
                ),
            );
            const list = element('ul', { class: 'login-ways' }, ...choices);
            parts.push(element('nav', { class: 'login-links', 'aria-label': 'Other ways to verify' }, 'Try another way:', list));
        }

        return { parts, first: sent ? box : press };
    };

    const draw = () => {
        const { name, logo, root, title, errors, ways, back, note } = options;
        const problem = own(errors, 'code') || Object.values(errors)[0];
        const said = problem ? { kind: 'error' as const, message: problem } : options.said;
        const heading = element('div', { class: 'login-title' }, name);
        if (logo) heading.replaceChildren(element('img', { class: 'login-logo', src: logo, alt: name }));
        // With no way to pass now there is no form: the step's own words say what the person can do.
        const way = ways.find(({ id }) => id === (chosen ?? options.way)) ?? ways[0];
        const asked = way && asking(way);
        const words = note && element('p', { class: asked ? 'login-links' : 'login-prompt' }, note);
        const out =
            back === null ? link('← Log out', () => send(`${root}/logout`, {})) : element('a', { href: back }, '← Back to log in');
        const page = element('div', { id: 'login' }, heading, element('h1', { class: 'login-title' }, title));
        if (said) page.append(notice(said));
        page.append(...(asked ? asked.parts : []));
        if (words) page.append(asked ? words : element('form', {}, words));
        page.append(element('p', { class: 'login-links' }, out));
        host.replaceChildren(element('main', { class: 'cms-login' }, page));
        (asked ? asked.first : out).focus();
    };
    draw();

    return {
        update(now) {
            // The answer to a form is a page with something to say, or with another way: nothing else draws it again.
            const same = (page: CodePage) => JSON.stringify([page.errors, page.said, page.ways, page.way, page.days, page.note]);
            const changed = same(now) !== same(options) || Object.keys(now.errors).length > 0;
            options = now;
            if (!changed) return;
            chosen = null;
            draw();
        },
        destroy: () => host.replaceChildren(),
    };
}

// ── The sections of Profile and Edit User ──────────────────────────────────────────────────────────────────────────

interface Button {
    action: string;
    label: string;
    look?: 'primary' | 'delete';
    confirm?: string;
    with?: Record<string, string>;
}

interface Item {
    label: string;
    href?: string;
    /** What is read out in place of the label. */
    says?: string;
    /** The name of one of the admin's icons. */
    icon?: string;
    warns?: boolean;
}

type Part =
    | { part: 'text'; text: string }
    | { part: 'items'; items: Item[] }
    | { part: 'item'; label: string; item: Item }
    | { part: 'notice'; notice: Notice }
    | { part: 'row'; label: string; text: string; button?: Button }
    | { part: 'field'; field: FormField; value: string }
    | { part: 'code'; key: string; label: string }
    | { part: 'buttons'; buttons: Button[] }
    | { part: 'squares'; label: string; across: number; dark: string }
    | { part: 'codes'; codes: string[] }
    | { part: 'heading'; text: string }
    | { part: 'lines'; label: string; text: string }

interface Card {
    parts: Part[];
}

interface Sections {
    /** Where a section's buttons are asked for: `{at}/{section}/{action}`. */
    at?: string;
    /** Where every button is asked for, with its action among what is sent: the card of a resource (card.rs). */
    to?: string;
    /** A section without a title has a label, which is read out in its place. */
    sections: { id: string; title?: string; label?: string; card: Card | null }[];
    /** A way back, on a page that shows nothing else. */
    back?: { href: string; label: string };
}

/** What a pressed button is answered with: see `Told` in section.rs. */
interface Told {
    notice?: Notice;
    card?: Card | null;
    errors?: Record<string, string>;
    password?: string;
    /** The page to go to in place of this one, loaded afresh. */
    leave?: string;
    /** For how many seconds the password counts that the card shows more for. */
    typed?: number;
}

const SIGNED_OUT = 'You are signed out. Reload the page and sign in again.';
const NOT_ALLOWED = 'Sorry, you are not allowed to do this. Reload the page to see how it stands now.';
const UNKNOWN = "It can't be told whether that was done. Reload the page to see how it stands now.";
/** How long a button waits for its answer, in milliseconds. */
const UNHEARD = 30_000;

async function press(url: string, sent: { action?: string } & Record<'values' | 'secrets', Record<string, string>>, password?: string): Promise<Told> {
    try {
        const response = await fetch(url, {
            method: 'POST',
            signal: AbortSignal.timeout(UNHEARD),
            credentials: 'same-origin',
            headers: {
                Accept: 'application/json',
                'Content-Type': 'application/json',
                'X-Requested-With': 'XMLHttpRequest',
                'X-XSRF-TOKEN': token(),
            },
            // A password goes as a JSON string, quotes included: the server trims every other string it reads.
            body: JSON.stringify({ ...sent, ...(password !== undefined && { password: JSON.stringify(password) }) }),
        });
        if (response.status === 401 || response.headers.has('X-CSRF-Error')) return { errors: { [FORM]: SIGNED_OUT } };
        if (response.status === 403 || response.status === 404) return { errors: { [FORM]: NOT_ALLOWED } };
        if (response.status === 200 || response.status === 422) return (await response.json()) as Told;
    } catch {
        // No answer, or one that can't be read, says neither that it was done nor that it wasn't.
    }

    return { errors: { [FORM]: UNKNOWN } };
}

/** A shape as the admin's icons are drawn. */
interface Shape {
    d: string;
    holes?: boolean;
}

/** The admin's own icons by name, from the page: they are in its script already. */
let shapes: Record<string, Shape> = {};

/** The icon of what wants attention. */
const WARNS: Shape = { d: 'M10 1.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 0 0 0-17ZM9 5.5h2v2H9ZM9 9h2v5.5H9Z', holes: true };

function svg<K extends keyof SVGElementTagNameMap>(tag: K, attributes: Record<string, string>, ...children: Node[]): SVGElementTagNameMap[K] {
    const made = document.createElementNS('http://www.w3.org/2000/svg', tag);
    for (const [name, value] of Object.entries(attributes)) made.setAttribute(name, value);
    made.append(...children);

    return made;
}

const icon = ({ d, holes }: Shape) =>
    svg('svg', { viewBox: '0 0 20 20', width: '20', height: '20', fill: 'currentColor', 'aria-hidden': 'true' }, svg('path', { d, ...(holes && { 'fill-rule': 'evenodd' }) }));

/** Something that is said in a few words, and may lead somewhere. Somebody may have chosen those words: a title, say. */
function item({ label, href, says, icon: name, warns }: Item): HTMLElement {
    const shape = warns ? WARNS : name !== undefined && Object.hasOwn(shapes, name) ? shapes[name] : undefined;
    const end = endOf(label, ALWAYS);
    const shown = end < label.length ? `${label.slice(0, end)}…` : label;

    return element(
        href === undefined ? 'span' : 'a',
        { ...(href !== undefined && { href }), ...(says !== undefined && { 'aria-label': says }), ...(warns && { class: 'panel-warns' }) },
        ...(shape ? [icon(shape)] : []),
        shown,
    );
}

/** How many light squares a scanner wants round a QR code. */
const EDGE = 4;

/** A picture of squares, as one path: each run of dark ones in a row is one rectangle of it. */
function squares({ label, across, dark }: { label: string; across: number; dark: string }): SVGSVGElement {
    const path: string[] = [];
    for (let top = 0; top * across < dark.length; top++) {
        const row = dark.slice(top * across, (top + 1) * across);
        for (const run of row.matchAll(/1+/g)) path.push(`M${run.index + EDGE} ${top + EDGE}h${run[0].length}v1h-${run[0].length}z`);
    }
    const size = across + EDGE * 2;
    const root = svg('svg', { class: 'panel-squares', viewBox: `0 0 ${size} ${size}`, role: 'img', 'aria-label': label, 'shape-rendering': 'crispEdges' });
    root.append(svg('path', { d: `M0 0h${size}v${size}h-${size}z`, fill: '#fff' }), svg('path', { d: path.join(''), fill: '#000' }));

    return root;
}

/** The codes, and a button that copies them. Where a browser gives no clipboard they are there to be selected. */
function codes(list: string[]): Node[] {
    const shown = element('ul', { class: 'panel-codes', role: 'list' }, ...list.map((one) => element('li', {}, one)));
    if (!navigator.clipboard) return [shown];
    const said = element('span', { 'aria-live': 'polite' });
    const copy = element('button', { type: 'button', class: 'button' }, 'Copy');
    copy.addEventListener('click', () => {
        navigator.clipboard.writeText(list.join('\n')).then(
            () => (said.textContent = 'Copied.'),
            () => (said.textContent = 'They could not be copied. Select them instead.'),
        );
    });

    return [shown, element('p', { class: 'panel-buttons' }, copy, said)];
}

/** A text with lines of its own, as it is. */
const lines = (label: string, text: string) =>
    element('pre', { class: 'panel-lines', tabindex: '0', role: 'group', 'aria-label': label }, ...written(text));

/**
 * What somebody typed into the fields of cards that are drawn again for them, by the page's address and the fields' ids.
 * A password isn't among it.
 */
const unsent = new Map<string, string>();

/** The field of such a card that they were typing into, and where in it. */
let typing: { id: string; from: number | null; to: number | null } | undefined;

/** Goes on there, once the card stands on the page again. */
function goOn() {
    const box = typing && (document.getElementById(typing.id) as HTMLInputElement | null);
    box?.focus({ preventScroll: true });
    if (box && typing!.from !== null) box.setSelectionRange(typing!.from, typing!.to);
    typing = undefined;
}

/** How many presses are on their way. The page waits for them before it is loaded again. */
let presses = 0;
function waits(more: 1 | -1) {
    presses += more;
    document.documentElement.toggleAttribute(PRESSES, presses > 0);
    if (presses === 0) document.dispatchEvent(new Event(PRESSED));
}

/** What a card says of a press that was on its way while the card or its page was drawn again. No words of the answer's. */
const MEANWHILE: Record<string, Notice> = {
    done: { kind: 'success', message: 'What you pressed was done, and this page was drawn again meanwhile.' },
    not: { kind: 'error', message: "What you pressed wasn't done: this page was drawn again meanwhile. Press it again." },
    unknown: { kind: 'error', message: "It can't be told whether what you pressed was done. This page was drawn again meanwhile." },
};
/** Which of them, for which card, and when: whoever comes back much later isn't told. */
type Meanwhile = [card: string, what: string, at: number];
const FRESH = 60_000;
let meanwhile: Meanwhile | undefined;

function tell(card: string, what: string) {
    meanwhile = [card, what, Date.now()];
    try {
        sessionStorage.setItem(TOLD, JSON.stringify(meanwhile));
    } catch {
        // A browser that keeps nothing says it as long as the page stands.
    }
    document.dispatchEvent(new Event(TOLD));
}

/** What `card` has to say of such a press, once. */
function told(card: string): Notice | undefined {
    let one = meanwhile;
    try {
        one ??= JSON.parse(sessionStorage.getItem(TOLD) ?? 'null') ?? undefined;
        if (one?.[0] === card) sessionStorage.removeItem(TOLD);
    } catch {
        // As above.
    }
    if (one?.[0] !== card) return undefined;
    meanwhile = undefined;

    return Date.now() - one[2] < FRESH ? MEANWHILE[one[1]] : undefined;
}

/** `level` is that of a card's own headings. */
function section({ at, to }: Sections, { id, title, label, card: first }: Sections['sections'][number], level: 'h2' | 'h3' = 'h2') {
    const body = element('div');
    const heading = title ? element('h2', { tabindex: '-1' }, title) : element('div', { tabindex: '-1' });
    const root = element('section', { class: 'panel-section', 'aria-label': title ?? label ?? '' }, heading, body);
    let busy = false;
    let fields = new Map<string, Drawn>();
    let given: Record<string, string> = {};
    /** Whether all but what is typed is taken away. */
    let isStripped = false;
    const here = `${location.pathname} ${id}`;
    const isTyped = ([key, field]: [string, Drawn]) => !field.secret && field.value() !== given[key];

    const draw = (card: Card | null, said?: Notice) => {
        isStripped = false;
        room = { left: AT_ONCE };
        fields = new Map();
        given = {};
        const top = element('div');
        const asks = element('div');
        const form = element('form', { novalidate: '', 'data-words': '' });
        if (said) top.append(notice(said));
        if (!card) form.append(element('p', {}, "This part of the page can't be shown right now. Reload the page in a minute."));

        const isGone = () => !form.isConnected || isStripped;
        const pressed = async (button: Button, password?: string) => {
            if (busy || isStripped || (button.confirm && password === undefined && !(await sure(button.confirm)))) return;
            // It was drawn again while the question stood open.
            if (isGone()) return tell(here, 'not');
            waits(1);
            try {
                await send(button, password);
            } finally {
                waits(-1);
            }
        };
        const send = async ({ action, with: more }: Button, password?: string) => {
            busy = true;
            for (const button of root.querySelectorAll('button')) button.classList.add('disabled');
            const typed = (secret: boolean) =>
                Object.fromEntries([...fields].filter(([, field]) => field.secret === secret && (!secret || field.value())).map(([key, field]) => [key, field.value()]));
            const sent = { ...(to && { action }), values: { ...typed(false), ...more }, secrets: typed(true) };
            const begun = Date.now();
            const answer = await press(to ?? `${at}/${id}/${action}`, sent, password);
            busy = false;
            for (const button of root.querySelectorAll('button')) button.classList.remove('disabled');
            // The card was drawn again, or its page was left, while the answer was on its way.
            const away = () => {
                const isLeft = here !== `${location.pathname} ${id}`;
                if (!isLeft) tell(here, answer.errors?.[FORM] === UNKNOWN ? 'unknown' : answer.errors || answer.password !== undefined ? 'not' : 'done');
            };
            if (isGone()) return away();
            if (answer.leave !== undefined) return location.assign(answer.leave);
            top.replaceChildren();
            if (answer.password !== undefined) return ask({ action, label: '', ...(more && { with: more }) }, answer.password, password !== undefined);
            asks.replaceChildren();
            if (answer.errors) {
                const rest = say(fields, answer.errors);
                if (rest !== '') top.append(notice({ kind: 'error', message: rest }));
                return;
            }
            if (answer.typed !== undefined) document.dispatchEvent(new CustomEvent(TYPED, { detail: { typed: answer.typed, sent: begun } }));
            // Somebody signed out meanwhile, and nothing is left of the page.
            if (isGone()) return away();
            draw(answer.card ?? null, answer.notice);
            heading.focus();
        };
        /** The person's password, wanted before `button` does anything. */
        const ask = (button: Button, why: string, wrong: boolean) => {
            const password = element('input', { id: `${id}-password`, type: 'password', class: 'regular-text', autocomplete: 'current-password' });
            const cancel = element('button', { type: 'button', class: 'button-link' }, 'Cancel');
            cancel.addEventListener('click', () => asks.replaceChildren());
            const box = element(
                'form',
                { class: 'panel-ask' },
                wrong ? element('p', { class: 'field-error', role: 'alert' }, why) : element('p', {}, why),
                element('p', {}, element('label', { for: password.id }, 'Your password'), ' ', password),
                element('div', { class: 'panel-buttons' }, element('button', { type: 'submit', class: 'button button-primary' }, 'Confirm'), cancel),
            );
            box.addEventListener('submit', (event) => {
                event.preventDefault();
                void pressed(button, password.value);
            });
            asks.replaceChildren(box);
            password.focus();
        };
        const pressable = (button: Button, type: 'button' | 'submit' = 'button') => {
            const look = button.look === 'primary' ? 'button button-primary' : button.look === 'delete' ? 'button-link button-link-delete' : 'button';
            const made = element('button', { type, class: look }, button.label);
            if (type === 'button') made.addEventListener('click', () => void pressed(button));

            return made;
        };

        let rows: HTMLElement[] = [];
        let first: Button | undefined;
        const flush = () => {
            if (rows.length > 0) form.append(table(...rows));
            rows = [];
        };
        for (const part of card?.parts ?? []) {
            if (part.part === 'row') {
                const said = element('div', { class: 'panel-row' }, element('span', {}, ...written(part.text)), ...(part.button ? [pressable(part.button)] : []));
                rows.push(line(part.label, said));
            } else if (part.part === 'item') {
                rows.push(line(part.label, item(part.item)));
            } else if (part.part === 'field' || part.part === 'code') {
                const key = part.part === 'field' ? part.field.key : part.key;
                let made: Drawn;
                given[key] = part.part === 'field' ? part.value : '';
                const value = unsent.get(`${here}-${key}`) ?? given[key];
                if (part.part === 'field') made = drawn(part.field, `${id}-${key}`, value);
                else {
                    const box = element('input', {
                        id: `${id}-${key}`,
                        class: 'regular-text',
                        inputmode: 'numeric',
                        autocomplete: 'one-time-code',
                        maxlength: '64',
                    });
                    box.value = value;
                    made = row(part.label, false, null, box.id, { root: box, value: () => box.value });
                }
                fields.set(key, made);
                rows.push(made.row);
            } else {
                flush();
                if (part.part === 'text') form.append(element('p', {}, ...written(part.text)));
                else if (part.part === 'notice') form.append(notice(part.notice));
                else if (part.part === 'squares') form.append(squares(part));
                else if (part.part === 'codes') form.append(...codes(part.codes));
                else if (part.part === 'items') form.append(element('ul', { class: 'at-a-glance', role: 'list' }, ...part.items.map((one) => element('li', {}, item(one)))));
                else if (part.part === 'heading') form.append(element(level, {}, part.text));
                else if (part.part === 'lines') form.append(lines(part.label, part.text));
                else {
                    // Enter in a field presses the first of the card's own buttons.
                    const buttons = part.buttons.map((button) => pressable(button, first === undefined && (first = button) ? 'submit' : 'button'));
                    form.append(element('p', { class: 'panel-buttons' }, ...buttons));
                }
            }
        }
        flush();
        form.addEventListener('submit', (event) => {
            event.preventDefault();
            if (first) void pressed(first);
        });
        body.replaceChildren(top, asks, form);
    };
    draw(first, told(here));

    return {
        root,
        /** Keeps what was typed for the next drawing. */
        keep() {
            for (const [key, field] of [...fields].filter(isTyped)) unsent.set(`${here}-${key}`, field.value());
            const box = document.activeElement as HTMLInputElement | null;
            if (box?.id && body.contains(box)) typing = { id: box.id, from: box.selectionStart ?? null, to: box.selectionEnd };
        },
        /** Takes everything away but what was typed, and whoever types goes on. */
        strip() {
            if (isStripped) return;
            isStripped = true;
            const kept = [...fields].filter(isTyped).map(([, { root }]) => root);
            for (const one of body.querySelectorAll('*')) if (!kept.some((root) => root.contains(one) || one.contains(root))) one.remove();
        },
        /** Draws it as it was at first, when the server has nothing else for it now. */
        restore() {
            if (isStripped) draw(first, told(here));
        },
        /** Says what became of a press that was made before it was drawn. */
        tells() {
            const said = !isStripped && root.isConnected && told(here);
            if (said) body.prepend(notice(said));
        },
    };
}

/** What packages show of a person, each under its heading. */
export function sections(host: HTMLElement, options: Sections, icons = shapes): Mounted<Sections> {
    style();
    shapes = icons;
    const back = options.back ? [element('p', {}, element('a', { href: options.back.href }, `← ${options.back.label}`))] : [];
    const drawn = options.sections.map((one) => section(options, one));
    unsent.clear();
    host.replaceChildren(...back, ...drawn.map(({ root }) => root));
    goOn();
    const isBare = () => document.documentElement.hasAttribute(DRAWS_AGAIN);
    const each = (does: 'keep' | 'strip' | 'restore' | 'tells') => {
        for (const one of drawn) one[does]();
    };
    const bare = () => {
        // They may have gone to another place on the page since it was told last.
        typing = undefined;
        each('keep');
        each(isBare() ? 'strip' : 'restore');
        if (isBare()) return;
        unsent.clear();
        goOn();
    };
    const tells = () => each('tells');
    document.addEventListener(BARE, bare);
    document.addEventListener(TOLD, tells);
    // Its file came late, and what it is told may be over already.
    if (isBare()) bare();

    return {
        destroy() {
            document.removeEventListener(BARE, bare);
            document.removeEventListener(TOLD, tells);
            if (isBare()) each('keep');
            host.replaceChildren();
        },
    };
}

// ── The boxes of the Dashboard ─────────────────────────────────────────────────────────────────────────────────────

interface Boxes {
    /** Where they are asked for, and `{at}/{box}` where a button of one is. */
    at: string;
    boxes: { id: string; title: string }[];
}

/**
 * Asks for the boxes, and hands each on as soon as its line is there: a slow one keeps none waiting. A line without a card
 * is a box that has nothing to show, and one whose card is null is one that failed.
 */
async function load(at: string, signal: AbortSignal, draw: (id: string, card?: Card | null) => void): Promise<void> {
    const response = await fetch(at, { signal, credentials: 'same-origin', headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' } });
    if (response.status !== 200 || !response.body) return;
    const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
    let read = '';
    for (;;) {
        const { done, value } = await reader.read();
        if (done) return;
        const lines = (read + value).split('\n');
        // What stands behind the last newline is still on its way.
        read = lines.pop()!;
        for (const one of lines) {
            const { id, card } = JSON.parse(one) as { id: string; card?: Card | null };
            draw(id, card);
        }
    }
}

/** Draws a place for each box, and each box there when it has come. What it answers ends that. */
function asked(host: HTMLElement, { at, boxes }: Boxes): () => void {
    const places = new Map(
        boxes.map(({ id, title }) => {
            const inside = element('div', { class: 'inside', 'aria-busy': 'true' }, element('p', {}, 'Loading…'));

            return [id, { title, inside, root: element('div', { class: 'postbox' }, element('h2', { class: 'hndle' }, title), inside) }];
        }),
    );
    host.replaceChildren(element('div', { class: 'dashboard-widgets' }, ...[...places.values()].map(({ root }) => root)));
    const draw = (id: string, card?: Card | null) => {
        const place = places.get(id);
        if (!place) return;
        places.delete(id);
        if (card === undefined) return place.root.remove();
        place.inside.removeAttribute('aria-busy');
        place.inside.replaceChildren(section({ to: `${at}/${id}`, sections: [] }, { id, label: place.title, card }, 'h3').root);
    };
    const left = new AbortController();
    const end = () => left.abort();
    const unheard = window.setTimeout(end, UNHEARD);
    void load(at, left.signal, draw)
        // Whatever ended it, the boxes that weren't answered say so.
        .catch(() => undefined)
        .finally(() => {
            window.clearTimeout(unheard);
            for (const id of places.keys()) draw(id, null);
        });

    return () => {
        // Nobody sees them any more: none is drawn as one that failed.
        places.clear();
        end();
    };
}

/** What packages show on the Dashboard, each in a box of its own. The page is there before them. */
export function boxes(host: HTMLElement, options: Boxes, icons = shapes): Mounted<Boxes> {
    style();
    shapes = icons;
    let end = asked(host, options);

    return {
        /** The Dashboard was asked for once more. */
        update(options) {
            end();
            end = asked(host, options);
        },
        destroy() {
            end();
            host.replaceChildren();
        },
    };
}

// ── A settings screen ──────────────────────────────────────────────────────────────────────────────────────────────

interface Settings {
    errors: Record<string, string>;
    send: Send;
    action: string;
    groups: { title: string; text?: string; fields: { field: FormField; when?: When }[] }[];
    values: Record<string, string>;
    /** A fingerprint of what the form shows, which a save sends back. */
    seen: string;
    /** Whether every save takes the person's own password. */
    password?: boolean;
}

/** Their own password's place among what is wrong: no field of a screen can have this name. See `OWN_PASSWORD` in settings.rs. */
const OWN_PASSWORD = '_password';

/** A package's settings: groups of fields under headings, each shown for the choices it is for. */
export function settings(host: HTMLElement, first: Settings): Mounted<Settings> {
    style();
    let options = first;
    let fields = new Map<string, Drawn>();
    let top = element('div');

    const problems = () => {
        const rest = say(fields, options.errors);
        top.replaceChildren(...(rest === '' ? [] : [notice({ kind: 'error', message: rest })]));
    };
    const draw = () => {
        const { groups, values } = options;
        fields = new Map();
        top = element('div');
        const save = element('button', { type: 'submit', class: 'button button-primary' }, 'Save Changes');
        const form = element('form', { novalidate: '', 'data-words': '' });
        for (const { title, text, fields: inside } of groups) {
            const rows = inside.map(({ field }) => {
                const made = drawn(field, `field-${field.key}`, own(values, field.key));
                fields.set(field.key, made);

                return made.row;
            });
            form.append(element('h2', {}, title), ...(text ? [element('p', {}, text)] : []), table(...rows));
        }
        let own_password: Drawn | undefined;
        if (options.password) {
            const box = element('input', { id: OWN_PASSWORD, type: 'password', class: 'regular-text', autocomplete: 'current-password' });
            own_password = row('Your password', true, 'Saving these settings takes it each time.', box.id, {
                root: box,
                value: () => (box.value ? JSON.stringify(box.value) : ''),
                clear: () => void (box.value = ''),
            });
            fields.set(OWN_PASSWORD, own_password);
            form.append(table(own_password.row));
        }
        form.append(element('p', { class: 'submit' }, save));
        const show = () => {
            const showing = new Map<string, string>();
            for (const { field, when } of groups.flatMap(({ fields }) => fields)) {
                const made = fields.get(field.key)!;
                const shows = holds(when, showing);
                made.row.hidden = !shows;
                if (shows) showing.set(field.key, made.value());
            }
        };
        form.addEventListener('change', show);
        form.addEventListener('submit', (event) => {
            event.preventDefault();
            if (save.disabled) return;
            save.disabled = true;
            const values = Object.fromEntries([...fields].filter(([, field]) => field !== own_password).map(([key, field]) => [key, field.value()]));
            options.send('put', options.action, { seen: options.seen, values, ...(own_password && { password: own_password.value() }) }, () => {
                save.disabled = false;
                // Passwords leave the form once it is sent, whether or not it was accepted.
                for (const field of fields.values()) field.clear();
            });
        });
        show();
        host.replaceChildren(top, form);
        problems();
    };
    draw();

    return {
        update(now) {
            // What was typed stays while the screen shows the settings it was typed over: a save that was refused.
            const fresh = now.seen !== options.seen || now.action !== options.action;
            options = now;
            if (fresh) draw();
            else problems();
        },
        destroy: () => host.replaceChildren(),
    };
}
