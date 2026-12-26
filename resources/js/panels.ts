// What packages add to the admin, drawn from what the server says of it: the page that asks for a code after the
// password, a package's sections on Profile and Edit User, and a settings screen.
//
// This file is built on its own, as dist/panels.js, and only the pages that show one of the three fetch it. It has no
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

/** To be called before a page is drawn. */
function style() {
    letters.clear();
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

/** How many letters a word has at most before its line ends, and how many different ones a card has. */
const LONGEST = 100;
const MOST_LETTERS = 6_000;

/** How long a line with words in both directions is at most, and how often the words of a text may turn. */
const LONGEST_TURNING = 2_000;
const MOST_TURNS = 20_000;

/** A space, but for those that keep two words together, what ends a line, and what words are made of. */
const SPACE = /[^\S\u00a0\u2007\u202f\ufeff]/;
const ENDS = /[\n\r\v\f\u2028\u2029]/;
const WORD = /[\p{L}\p{N}]/u;
const CHINESE = /\p{Unified_Ideograph}/u;

/** Letters that are read from right to left, and signs that turn the direction of others. */
const TURNING = /[\u0590-\u08ff\u200f\u202a-\u202e\u2066-\u2069\ufb1d-\ufdff\ufe70-\ufefe\u{10800}-\u{10fff}\u{1e800}-\u{1efff}]/u;

/**
 * Ends the line inside words that are longer than any, in all the texts it is given: one word may stand in many
 * elements. To find where a line can end in a word of some thousand letters holds a browser for minutes. An element that
 * only allows an end there, or a letter that does, frees one browser and holds another.
 *
 * A browser may end a line by itself at a space between two words, and between two characters of Chinese, which has no
 * spaces. Not where a sign stands beside the space, as in `( a` and `a ,`: for it all of that is one word.
 *
 * A line in which words go both ways is a word of its own kind: the time for it grows with its square.
 */
function shortener() {
    let word = 0;
    let line = 0;
    let isTurning = false;
    let wasChinese = false;
    /** The last letter that is no space, and whether spaces stand behind it. */
    let last = '';
    let wasSpace = false;
    const begin = () => {
        word = line = 0;
        isTurning = false;
    };

    return {
        /** What follows begins a line. */
        begin,
        pieces(text: string): (Node | string)[] {
            const pieces: (Node | string)[] = [];
            let piece = '';
            /** Behind the last space of the piece. */
            let gap = 0;
            for (const letter of text) {
                const isSpace = SPACE.test(letter);
                const isChinese = CHINESE.test(letter);
                word++;
                line++;
                if (ENDS.test(letter)) begin();
                else {
                    isTurning ||= TURNING.test(letter);
                    if ((isChinese && wasChinese) || (!isSpace && wasSpace && WORD.test(last) && WORD.test(letter))) word = 1;
                    if (word > LONGEST || (isTurning && line > LONGEST_TURNING)) {
                        const next = piece.slice(gap || piece.length);
                        pieces.push(piece.slice(0, piece.length - next.length), document.createElement('br'));
                        piece = next;
                        word = line = next.length + 1;
                        isTurning = TURNING.test(next + letter);
                        gap = 0;
                    }
                }
                wasChinese = isChinese;
                wasSpace = isSpace;
                piece += letter;
                if (isSpace) gap = piece.length;
                else last = letter;
            }

            return [...pieces, piece];
        },
    };
}

/** The different letters of the card that is drawn. */
const letters = new Set<string>();

/** How often the words of `text` change between left to right and right to left. */
function turnsOf(text: string): number {
    if (!TURNING.test(text)) return 0;
    let turns = 0;
    let wasTurning = false;
    for (const letter of text) {
        const isTurning = TURNING.test(letter);
        if (isTurning === wasTurning || !(isTurning || WORD.test(letter))) continue;
        wasTurning = isTurning;
        turns++;
    }

    return turns;
}

/**
 * Each letter of its own is looked for in one font after the other: Chinese has some four thousand in use. And each
 * change of direction is laid out by itself. `seen` are the letters that are drawn beside it.
 */
function isTooMuch(text: string, seen = letters): boolean {
    const more = new Set(text);
    for (const letter of seen) more.delete(letter);
    if (seen.size + more.size > MOST_LETTERS || turnsOf(text) > MOST_TURNS) return true;
    for (const letter of more) seen.add(letter);

    return false;
}

const TOO_MUCH = "This can't be shown: there is too much in it.";

/** A text that somebody else may have written, for a place on the page. */
const written = (text: string, seen = letters) => (isTooMuch(text, seen) ? [TOO_MUCH] : shortener().pieces(text));

/** What is `Object`'s own under a key a package or a visitor chose is not the record's. */
const own = (record: Record<string, string>, key: string) => (Object.hasOwn(record, key) ? record[key]! : '');

function notice({ kind, message }: Notice): HTMLElement {
    return element(
        'div',
        { class: `notice notice-${kind} inline`, role: kind === 'error' ? 'alert' : 'status' },
        // The answer to a press says why, whatever stands in the card under it.
        element('p', {}, ...written(message, new Set())),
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
 *
 * None of these makes a browser read what follows as anything but HTML, as a `style` or a `title` does. So what is
 * written with them alone is read as nothing else.
 */
const WRITTEN = new Set(
    (
        'a abbr address area article aside b blockquote br caption center cite code dd del dfn div dl dt em figcaption figure footer h1 h2 h3 h4 h5 h6 header ' +
        'hr i ins kbd li main mark nav ol p pre q s samp section small span strike strong sub sup table tbody td tfoot th thead tr tt u ul var wbr'
    ).split(' '),
);

/** What browsers put on lines of its own, and what is no part of a letter: for these stands a `div`. */
const ON_LINES = new Set('details dialog dir fieldset form hgroup legend menu optgroup option search summary'.split(' '));

/** What stands in a line, so that a word goes on from one into the next. */
const IN_LINE = new Set('a abbr b cite code del dfn em i ins kbd mark q s samp small span strike strong sub sup tt u var wbr'.split(' '));

/** What says how a list counts and which cells belong together, and what it may say. */
const COUNTS = [
    ['colspan', /^[2-9]$/],
    ['rowspan', /^[2-9]$|^[1-9]\d$/],
    ['start', /^-?\d{1,5}$/],
    ['value', /^-?\d{1,5}$/],
    ['type', /^[1aAiI]$/],
    ['reversed', /^/],
] as const;

/** How many rows all cells together may reach over that reach over more than one. */
const MOST_ROWS = 2_000;

/** Signs that turn the direction of what follows. A letter's own words say theirs. */
const TURNS = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;

/** How much of an address is said, in characters, and how long the name of a host can be. */
const MOST_OF_AN_ADDRESS = 2_000;
const LONGEST_HOST = 253;

/** What goes with all it holds: no words of a letter, but something to be read by a program, and pages of their own. */
const WHOLE = new Set('iframe math noembed noframes script style svg template title'.split(' '));

/** How many elements are drawn, how deep one stands in others, and how long reading may take, in milliseconds. */
const MOST_ELEMENTS = 10_000;
const MOST_DEEP = 150;
/** How deep in elements of a line: each splits wherever the direction of the words changes. A link is always one. */
const MOST_IN_LINE = 12;
const PATIENCE = 2_000;

/**
 * How many brackets are read. Rules inside rules, or conditions inside conditions in an attribute, some thousands deep,
 * end the whole tab in some browsers and hold it for half a minute in others, as soon as they are read. A pair with only
 * words in it, as in `rgb(1, 2, 3)` or `(555) 010`, is nowhere deep and isn't counted. HTML has two more ways to write
 * a bracket: by its number and by its name.
 */
const MOST_BRACKETS = 2_000;
const PAIR = /\([^()[\]{}"'\\/&]*\)/g;
const BRACKET = /[([{]|&(?:#0*(?:40|91|123)(?!\d)|#x0*(?:28|5b|7b)(?![\da-f])|lpar|lsqb|lbrack|lcub|lbrace)/i;

/** How much of it is read before that is looked at, in characters. */
const PIECE = 100;

/**
 * What a frame begins with. The policy is in front of all that is drawn. Letters have sizes that don't multiply: a
 * heading in a heading, a hundred deep, is one letter as large as a house, and some browsers draw at it for minutes.
 */
const HEAD =
    `<!doctype html><html dir="auto"><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">` +
    '<style>*{font-size:14px}h1{font-size:24px}h2{font-size:20px}h3{font-size:17px}small,sub,sup{font-size:12px}body{font-family:sans-serif;line-height:1.5;overflow-wrap:anywhere}' +
    // Each part in the direction of its own first word.
    'p,div,li,td,th,h1,h2,h3,h4,h5,h6,dt,dd,blockquote{unicode-bidi:plaintext;text-align:start}' +
    'td,th{padding:2px 8px 2px 0;vertical-align:top}a{color:#2271b1;text-decoration:underline}</style>';

/**
 * Reads `html` as the frame would, for no page. A few kilobytes can be read as a million elements, which holds a
 * browser for minutes, and nothing stops it once it has them all. So it is read piece by piece, and `null` is what was
 * too much.
 */
function read(html: string): Document | null {
    const page = document.implementation.createHTMLDocument();
    const all = page.getElementsByTagName('*');
    const until = performance.now() + PATIENCE;
    page.open();
    page.write(HEAD);
    for (let at = 0; at < html.length; at += PIECE) {
        page.write(html.slice(at, at + PIECE));
        if (all.length > MOST_ELEMENTS || performance.now() > until) return null;
    }
    page.close();

    return page;
}

/** An address as a browser reads it, if it is one. */
function asAddress(address: string, base?: string): URL | undefined {
    try {
        return new URL(address, base);
    } catch {
        return undefined;
    }
}

/** `said`, what a letter calls its base, if a browser would go by it. Each link is read with it, so a long one is its host alone. */
function baseOf(said: string): string | undefined {
    const base = asAddress(said);
    const short = base && base.href.length > MOST_OF_AN_ADDRESS ? asAddress('/', base.href) : base;

    return short && short.href.length <= MOST_OF_AN_ADDRESS ? short.href : undefined;
}

/**
 * Where a link leads that says `href`, as a browser reads it. The host comes first: what may stand in front of it is
 * for signing in there, and looks like a host itself.
 */
function leadsTo(href: string, base: string | undefined): string {
    const url = asAddress(href, base);
    if (url && url.hostname.length > LONGEST_HOST) return '(nowhere: no host has so long a name)';
    if (url) url.username = url.password = '';
    const address = url?.href ?? href.trim().replace(TURNS, '');

    return address.length > MOST_OF_AN_ADDRESS ? `${address.slice(0, MOST_OF_AN_ADDRESS)}…` : address;
}

/** Boxes whose words nobody sees, or that have none. */
const WORDLESS = new Set('checkbox color file hidden password radio range'.split(' '));

/**
 * What stands on the page for a box or a button: its words, and where it sends what is typed, when that is somewhere
 * else than the form round it says. It may belong to another form, and it may have an address of its own.
 */
function wordsOf(one: Element, leads: (href: string) => string): string {
    let words = '';
    if (one instanceof HTMLInputElement && !WORDLESS.has(one.type)) words = (one.type === 'image' ? one.alt : one.value || one.placeholder) + ' ';
    if (!(one instanceof HTMLInputElement || one instanceof HTMLButtonElement) || !['submit', 'image'].includes(one.type)) return words;
    const own = one.getAttribute('formaction');
    const to = own ?? (one.form === one.closest('form') ? null : one.form?.getAttribute('action'));

    return to ? `${words}(goes to ${leads(to)}) ` : words;
}

/**
 * The page a frame draws for `html`: its words, as headings, lists and tables, and nothing of how whoever wrote it
 * wants them to look. A box in a box, a border, a drawing or a height is enough to hold a browser for minutes, in some
 * of them with less than a kilobyte, and each engine has others. There is no address on anything, either. A link says
 * where it leads when it is pointed at, and leads nowhere: with its address on it a browser may look the name up when
 * the page is drawn, or connect when the link is pressed, and either tells whoever wrote it that it was opened. For a
 * picture stands what is said in its place.
 *
 * What is drawn is made anew. It is read once more as the frame will read it, which can be more than was written: what
 * is open when a paragraph ends is opened again in the next one. `null` is too much to draw.
 */
function toDraw(html: string): string | null {
    if (html.replace(PAIR, '').split(BRACKET).length > MOST_BRACKETS) return null;
    const given = read(html);
    if (!given) return null;
    const { body } = document.implementation.createHTMLDocument();
    // One in a drawing is no base, though it is called so.
    const base = baseOf([...given.querySelectorAll('base[href]')].find((one) => one instanceof HTMLBaseElement)?.getAttribute('href') ?? '');
    const goesTo = (href: string) => leadsTo(href, base);
    for (const drawing of given.querySelectorAll('svg, math')) drawing.replaceWith('(a drawing that isn’t shown) ');
    const { begin, pieces } = shortener();
    let line: Element = body;
    let reached = 0;
    /** Where what an element holds is drawn, how deep that is, also in a line, and what the line belongs to that it stands in. */
    const places = new Map<Node, readonly [into: Element, deep: number, among: number, line: Element]>([[given, [body, 0, 0, body]]]);
    const walk = document.createTreeWalker(given, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, (one) =>
        WHOLE.has((one as Element).localName) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT,
    );
    while (walk.nextNode()) {
        const one = walk.currentNode as Element | Text;
        const place = places.get(one.parentNode!)!;
        const [into, deep, among, its] = place;
        const name = one instanceof Text ? '' : one.localName;
        if (one instanceof Text || name === 'img') {
            // Another cell or paragraph than the last words: a line begins.
            if (its !== line) begin();
            line = its;
            const text = one instanceof Text ? one.data : (one.getAttribute('alt') ?? '');
            into.append(...pieces(text.replace(TURNS, '')));
        } else if (name === 'input' || name === 'button') {
            into.append(...pieces(wordsOf(one, goesTo).replace(TURNS, '')));
            places.set(one, place);
        } else if (!(WRITTEN.has(name) || ON_LINES.has(name)) || deep === MOST_DEEP || (among >= MOST_IN_LINE && name !== 'a' && IN_LINE.has(name))) {
            places.set(one, place);
        } else {
            const made = body.ownerDocument.createElement(ON_LINES.has(name) ? 'div' : name === 'area' ? 'a' : name);
            for (const [count, says] of COUNTS) {
                const value = one.getAttribute(count);
                if (value !== null && says.test(value)) made.setAttribute(count, value);
            }
            reached += Number(made.getAttribute('rowspan') ?? 0);
            if (reached > MOST_ROWS) return null;
            const href = name === 'a' || name === 'area' ? one.getAttribute('href') : '';
            if (href) made.title = goesTo(href);
            const action = name === 'form' && one.getAttribute('action');
            if (action) made.append(...pieces(`(What is filled in here goes to ${goesTo(action)}) `.replace(TURNS, '')));
            if (name === 'area') made.append(...pieces((one.getAttribute('alt') ?? '').replace(TURNS, '')));
            into.append(made);
            if (name === 'br' || name === 'hr') begin();
            places.set(one, IN_LINE.has(name) ? [made, deep + 1, among + 1, its] : [made, deep + 1, among, made]);
        }
    }
    for (const link of body.querySelectorAll('a[title]')) if (!/\S/.test(link.textContent)) link.append('(a link without words)');
    if (isTooMuch(body.textContent)) return null;
    const page = body.innerHTML;

    return read(page) && HEAD + page;
}

/** A text with lines of its own, as it is. */
const lines = (label: string, text: string) =>
    isTooMuch(text)
        ? element('p', { tabindex: '-1' }, TOO_MUCH)
        : element('pre', { class: 'panel-lines', tabindex: '0', role: 'group', 'aria-label': label }, ...written(text));

/**
 * HTML from elsewhere, in a frame that runs nothing, sends nothing and fetches nothing. The sandbox keeps it from
 * scripts, forms, new windows, from sending itself on and from the page round it; the policy lets it fetch nothing. It
 * is drawn when somebody asks for it: a long one takes a moment, and the rest of the page is there all the same. And
 * whoever doesn't trust the drawing reads what it was made from.
 */
function frame({ label, html }: { label: string; html: string }): HTMLElement {
    const place = element('div');
    const button = (says: string, shown: () => HTMLElement) => {
        const made = element('button', { type: 'button', class: 'button' }, says);
        made.addEventListener('click', () => {
            const one = shown();
            place.replaceChildren(one);
            one.focus();
        });

        return made;
    };
    const page = button('Show it as a page', () => {
        const srcdoc = toDraw(html);
        if (srcdoc === null) return element('p', { tabindex: '-1' }, "This can't be shown as a page: there is too much in it.");

        return element('iframe', { class: 'panel-frame', title: label, sandbox: '', referrerpolicy: 'no-referrer', srcdoc });
    });

    return element('div', {}, element('p', { class: 'panel-buttons' }, page, button('Show its HTML', () => lines(`${label} as HTML`, html))), place);
}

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

function section({ at, to }: Sections, { id, title, label, card: first }: Sections['sections'][number]) {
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
        letters.clear();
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
                else if (part.part === 'heading') form.append(element('h2', {}, part.text));
                else if (part.part === 'lines') form.append(lines(part.label, part.text));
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
export function sections(host: HTMLElement, options: Sections): Mounted<Sections> {
    style();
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
