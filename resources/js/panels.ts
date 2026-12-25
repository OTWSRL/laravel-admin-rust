// What packages add to the admin, drawn from what the server says of it: the page that asks for a code after the
// password, a package's sections on Profile and Edit User, and a settings screen.
//
// This file is built on its own, as dist/panels.js, and only the pages that show one of the three fetch it. It has no
// part of the admin's script in it and the admin's script has no part of it: the page hands it an element and what to
// show, as it hands the editor one.
//
// Nothing here is what keeps a site safe. Who may see what, whether a password or a code is right, and what a value
// may be are the server's to judge. Whatever a package says is drawn as text: none of it is ever read as HTML.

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
.panel-frame{display:block;box-sizing:border-box;width:100%;height:480px;margin:12px 0;border:1px solid #dcdcde;background:#fff}
.panel-buttons{display:flex;flex-wrap:wrap;align-items:center;gap:8px 12px;margin:16px 0}
.panel-squares{display:block;width:220px;max-width:100%;height:auto;margin:12px 0;border:1px solid #dcdcde;background:#fff}
.panel-codes{display:grid;grid-template-columns:repeat(2,max-content);gap:6px 28px;margin:12px 0;padding:14px 18px;border:1px solid #dcdcde;background:#fff;list-style:none;font:14px/1.6 Consolas,Monaco,monospace;width:max-content;max-width:100%;box-sizing:border-box}
.panel-codes li{margin:0;user-select:all}
.panel-choices{margin:0;padding:0;border:0}
.cms-admin .form-table fieldset.panel-choices label{display:block;margin:0 0 6px}
.cms-login .login-links form.login-plain .button-link{text-decoration:none}
.form-table tr[hidden]{display:none!important}
`;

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

/** What is `Object`'s own under a key a package or a visitor chose is not the record's. */
const own = (record: Record<string, string>, key: string) => (Object.hasOwn(record, key) ? record[key]! : '');

function notice({ kind, message }: Notice): HTMLElement {
    return element(
        'div',
        { class: `notice notice-${kind} inline`, role: kind === 'error' ? 'alert' : 'status' },
        element('p', {}, message),
    );
}

/** The key of a problem that belongs to a whole form and not to one field. */
const FORM = '_form';

/** A field as it is drawn: its row of a form table, what it holds, and a place for what is wrong with it. */
interface Drawn {
    row: HTMLElement;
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

type Part =
    | { part: 'text'; text: string }
    | { part: 'notice'; notice: Notice }
    | { part: 'row'; label: string; text: string; button?: Button }
    | { part: 'field'; field: FormField; value: string }
    | { part: 'code'; key: string; label: string }
    | { part: 'buttons'; buttons: Button[] }
    | { part: 'squares'; label: string; across: number; dark: string }
    | { part: 'codes'; codes: string[] }
    | { part: 'heading'; text: string }
    | { part: 'lines'; label: string; text: string }
    | { part: 'frame'; label: string; html: string };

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

/** How many light squares a scanner wants round a QR code. */
const EDGE = 4;

/** A picture of squares, as one path: each run of dark ones in a row is one rectangle of it. */
function squares({ label, across, dark }: { label: string; across: number; dark: string }): SVGSVGElement {
    const svg = <K extends keyof SVGElementTagNameMap>(tag: K, attributes: Record<string, string>) => {
        const made = document.createElementNS('http://www.w3.org/2000/svg', tag);
        for (const [name, value] of Object.entries(attributes)) made.setAttribute(name, value);

        return made;
    };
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

/**
 * What a letter is written with. Of everything else in HTML from elsewhere only what it holds is drawn, which is looked
 * at in the same way: so a letter from a word processor, with elements of its own, keeps its words.
 */
const WRITTEN = new Set(
    (
        'a abbr acronym address article aside b bdi bdo big blockquote body br button caption center cite code col colgroup dd del details dfn dir div dl dt ' +
        'em fieldset figcaption figure font footer form h1 h2 h3 h4 h5 h6 head header hr html i img ins kbd label legend li main mark menu nav nobr ol p picture ' +
        'pre q rp rt ruby s samp section small span strike strong style sub summary sup table tbody td tfoot th thead time title tr tt u ul var wbr'
    ).split(' '),
);

/**
 * What goes with all it holds. A template becomes a part of the page of its own when a browser reads it, which nothing
 * here can look into, a frame brings a page of its own, in a drawing an animation writes an address back, and the
 * others hold no words but something to be read by a program.
 */
const WHOLE = new Set('iframe math noembed noframes script svg template'.split(' '));

/**
 * What a style may say: colours, letters, and boxes in lines and tables. Two kilobytes of grids inside grids hold a
 * browser for minutes, and so do columns, filters and shadows, and whatever browsers learn next.
 */
const LOOK = /^(?!.*(image|shadow))(color|background-color|clear|direction|display|float|height|visibility|width|(border|font|letter|line|list|margin|max|min|padding|table|text|vertical|white|word)-.*)$/;
/** What it may say it with: of all functions only colours. A `<` could end the style it stands in. */
const COSTLY = /box|flex|grid|<|[^ab]\(/;
/** Which elements it may be about: by their names, classes and what they are in. */
const SELECTOR = /^[\w\s.,#*>-]+$/;
/** How many steps all selectors may have together. Each is held against every element, and all it stands in. */
const MOST_STEPS = 500;

/**
 * How many brackets it may open. Rules inside rules, a few thousand deep, end the whole tab in some browsers, as soon
 * as they are read.
 */
const MOST_BRACKETS = 2_000;

/**
 * How many elements are drawn, how many each of them stands in, all added up, and how long reading them may take, in
 * milliseconds.
 */
const MOST_ELEMENTS = 10_000;
const MOST_DEPTH = 1_000_000;
const PATIENCE = 2_000;

/** How much of it is read before that is looked at, in characters. */
const PIECE = 100;

/** What a frame begins with. The policy is in front of all the HTML says, so nothing in it comes before that. */
const HEAD =
    `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'">` +
    '<style>a{color:#2271b1;text-decoration:underline}</style>';

/**
 * Whether `html` is too much to draw. A few kilobytes can be read as a million elements, which holds a browser for
 * minutes, and nothing stops it once it has them all. So it is read here piece by piece, to be thrown away.
 */
function isTooMuch(html: string): boolean {
    if (html.split(/[([{]/).length > MOST_BRACKETS) return true;
    const read = document.implementation.createHTMLDocument();
    const all = read.getElementsByTagName('*');
    const until = performance.now() + PATIENCE;
    read.open();
    read.write(HEAD);
    for (let at = 0; at < html.length; at += PIECE) {
        read.write(html.slice(at, at + PIECE));
        if (all.length > MOST_ELEMENTS || performance.now() > until) return true;
    }

    return false;
}

/** What of a style is drawn. */
function look(style: CSSStyleDeclaration): string {
    return Array.from(style)
        .filter((name) => LOOK.test(name) && !COSTLY.test(style.getPropertyValue(name)))
        .map((name) => `${name}:${style.getPropertyValue(name)}${style.getPropertyPriority(name) && '!important'}`)
        .join(';');
}

/** The same for all of a page's rules. The browser reads them, for no page. */
function looks(rules: string): string {
    const read = new CSSStyleSheet();
    read.replaceSync(rules);
    let left = MOST_STEPS;

    return Array.from(read.cssRules as Iterable<CSSRule> & ArrayLike<CSSRule>)
        .filter((rule) => rule instanceof CSSStyleRule)
        .filter(({ selectorText }) => SELECTOR.test(selectorText) && (left -= selectorText.split(/[\s,>]+/).length) >= 0)
        .map((rule) => `${rule.selectorText}{${look(rule.style)}}`)
        .join('');
}

/**
 * The page a frame draws for `html`: only what a letter is written with, and no address on anything. A link says where
 * it leads when it is pointed at, and leads nowhere. With its address on it a browser may look the name up when the
 * page is drawn, or connect when the link is pressed, and either tells whoever wrote it that it was opened; so does a
 * hint to connect beforehand, which no policy covers, and Firefox fetches a picture's `srcset` before it reads one. What is written down again can be read another way than it was,
 * so it is read as the frame will read it, until nothing is left to take out. `null` for what never gets there, and
 * for what is too much to draw.
 */
function toDraw(html: string): string | null {
    if (isTooMuch(html)) return null;
    for (let round = 0; round < 5; round++) {
        const read = new DOMParser().parseFromString(HEAD + html, 'text/html');
        const all = read.querySelectorAll('*');
        let clean = true;
        // The page, its head and the three this put there itself come first.
        const ours = [...all].slice(2, 5);
        const depths = new Map<Element | null, number>();
        let deep = 0;
        for (const one of all) {
            const depth = (depths.get(one.parentElement) ?? 0) + 1;
            depths.set(one, depth);
            if ((deep += depth) > MOST_DEPTH) return null;
            if (ours.includes(one)) continue;
            const change = (name: string, to: string | null) => {
                if (one.getAttribute(name) === to) return;
                clean = false;
                if (to === null) one.removeAttribute(name);
                else one.setAttribute(name, to);
            };
            if (!WRITTEN.has(one.localName)) {
                clean = false;
                one.replaceWith(...(WHOLE.has(one.localName) ? [] : one.childNodes));
                continue;
            }
            change('title', one.getAttribute('href') ?? one.getAttribute('title'));
            change('href', null);
            change('srcset', null);
            if (one.hasAttribute('style')) change('style', look((one as HTMLElement).style));
            if (one.localName !== 'style') continue;
            const rules = looks(one.textContent ?? '');
            clean &&= rules === one.textContent;
            one.textContent = rules;
        }
        if (clean) return HEAD + html;
        for (const one of ours) one.remove();
        html = read.documentElement.outerHTML;
    }

    return null;
}

/**
 * HTML from elsewhere, in a frame that runs nothing, sends nothing and fetches nothing. The sandbox keeps it from
 * scripts, forms, new windows, from sending itself on and from the page round it; the policy lets it use its own
 * styles and the pictures it carries. It is drawn when somebody asks for it: how long a browser needs for that is up
 * to whoever wrote it, and the rest of the page is there all the same.
 */
function frame({ label, html }: { label: string; html: string }): HTMLElement {
    const show = element('button', { type: 'button', class: 'button' }, 'Show it as it looks');
    const root = element('p', {}, show);
    show.addEventListener('click', () => {
        const srcdoc = toDraw(html);
        if (srcdoc === null) return root.replaceChildren("This can't be shown as it looks: there is too much in it.");
        const made = element('iframe', { class: 'panel-frame', title: label, sandbox: '', referrerpolicy: 'no-referrer', srcdoc });
        root.replaceWith(made);
        made.focus();
    });

    return root;
}

function section({ at, to }: Sections, { id, title, label, card: first }: Sections['sections'][number]): HTMLElement {
    const body = element('div');
    const heading = title ? element('h2', { tabindex: '-1' }, title) : element('div', { tabindex: '-1' });
    const root = element('section', { class: 'panel-section', 'aria-label': title ?? label ?? '' }, heading, body);
    let busy = false;

    const draw = (card: Card | null, said?: Notice) => {
        const fields = new Map<string, Drawn>();
        const top = element('div');
        const asks = element('div');
        const form = element('form', { novalidate: '' });
        if (said) top.append(notice(said));
        if (!card) form.append(element('p', {}, "This part of the page can't be shown right now. Reload the page in a minute."));

        const pressed = async ({ action, confirm, with: more }: Button, password?: string) => {
            if (busy || (confirm && password === undefined && !window.confirm(confirm))) return;
            busy = true;
            for (const button of root.querySelectorAll('button')) button.classList.add('disabled');
            const typed = (secret: boolean) =>
                Object.fromEntries([...fields].filter(([, field]) => field.secret === secret && (!secret || field.value())).map(([key, field]) => [key, field.value()]));
            const sent = { ...(to && { action }), values: { ...typed(false), ...more }, secrets: typed(true) };
            const told = await press(to ?? `${at}/${id}/${action}`, sent, password);
            busy = false;
            for (const button of root.querySelectorAll('button')) button.classList.remove('disabled');
            // The page was left, or drawn again, while the answer was on its way.
            if (!form.isConnected) return;
            if (told.leave !== undefined) return location.assign(told.leave);
            top.replaceChildren();
            if (told.password !== undefined) return ask({ action, label: '', ...(more && { with: more }) }, told.password, password !== undefined);
            asks.replaceChildren();
            if (told.errors) {
                const rest = say(fields, told.errors);
                if (rest !== '') top.append(notice({ kind: 'error', message: rest }));
                return;
            }
            draw(told.card ?? null, told.notice);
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
                const said = element('div', { class: 'panel-row' }, element('span', {}, part.text), ...(part.button ? [pressable(part.button)] : []));
                rows.push(line(part.label, said));
            } else if (part.part === 'field' || part.part === 'code') {
                const key = part.part === 'field' ? part.field.key : part.key;
                let made: Drawn;
                if (part.part === 'field') made = drawn(part.field, `${id}-${key}`, part.value);
                else {
                    const box = element('input', {
                        id: `${id}-${key}`,
                        class: 'regular-text',
                        inputmode: 'numeric',
                        autocomplete: 'one-time-code',
                        maxlength: '64',
                    });
                    made = row(part.label, false, null, box.id, { root: box, value: () => box.value });
                }
                fields.set(key, made);
                rows.push(made.row);
            } else {
                flush();
                if (part.part === 'text') form.append(element('p', {}, part.text));
                else if (part.part === 'notice') form.append(notice(part.notice));
                else if (part.part === 'squares') form.append(squares(part));
                else if (part.part === 'codes') form.append(...codes(part.codes));
                else if (part.part === 'heading') form.append(element('h2', {}, part.text));
                else if (part.part === 'lines') form.append(element('pre', { class: 'panel-lines', tabindex: '0', role: 'group', 'aria-label': part.label }, part.text));
                else if (part.part === 'frame') form.append(frame(part));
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
    draw(first);

    return root;
}

/** What packages show of a person, each under its heading. */
export function sections(host: HTMLElement, options: Sections): Mounted<Sections> {
    style();
    const back = options.back ? [element('p', {}, element('a', { href: options.back.href }, `← ${options.back.label}`))] : [];
    host.replaceChildren(...back, ...options.sections.map((one) => section(options, one)));

    return { destroy: () => host.replaceChildren() };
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
        const form = element('form', { novalidate: '' });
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
