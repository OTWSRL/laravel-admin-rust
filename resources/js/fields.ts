// The building blocks for a form's fields that hold several things: a tree of tick boxes, as WordPress's Categories
// box, and a box of tags with suggestions, as its Tags box.
//
// This file is built on its own, as dist/fields.js, and a page fetches it only when its form has one of the two. It
// has no part of the admin's script in it and the admin's script has no part of it: the page hands it an element and
// what to show, as it hands the editor one.
//
// Nothing here is what keeps a site safe. Which choices a person has, how many tags a record takes and which names
// are told to whom are the server's to judge, at the address this file asks and when the form is saved. What it
// draws, it draws as text and as elements it makes itself: no name is ever read as HTML.

import { token } from './token';

export interface Mounted {
    destroy(): void;
}

export interface FieldOptions<Extra> {
    /** The field's name, and the id of the element its label names. */
    key: string;
    id: string;
    label: string;
    value: string;
    /** What the field itself says: a list's choices, or where a tag box asks for names. */
    options: Extra;
    /** The admin's own address, which the paths in `options` are inside of. */
    root: string;
    disabled: boolean;
    invalid: boolean;
    describedBy?: string;
    onChange(value: string): void;
}

const STYLE = `
.categorychecklist .children{margin:6px 0 0 18px;padding:0;list-style:none}
@media (max-width:782px){.categorychecklist>li:first-child{margin-top:4px}}
.category-adder .button-link{margin:10px 0;font-weight:600}
.category-adder :is(input,select){display:block;box-sizing:border-box;width:100%;max-width:none;margin:0 0 1em}
.category-adder .field-error{margin:0 0 1em}
.category-adder .button+.field-error{margin-top:1em}
.tagsdiv{position:relative}
.tagsdiv .ajaxtag{display:flex;gap:6px}
.tagsdiv .newtag{flex:1;min-width:0;margin:0}
.tagsdiv .howto{margin:6px 0;color:#646970}
.tagsdiv ul{margin:0;padding:0;list-style:none}
.tagsdiv .tagchecklist{display:flex;flex-wrap:wrap;gap:2px 14px;margin:8px 0;font-size:13px;line-height:1.8}
.tagsdiv .tagchecklist li{display:flex;align-items:center;gap:4px;max-width:100%;overflow-wrap:anywhere}
.tagsdiv .ntdelbutton{flex:none;width:20px;height:20px;padding:0;border:0;border-radius:50%;background:none;color:var(--wp-highlight,#3858e9);font-size:18px;line-height:18px;cursor:pointer}
.tagsdiv .ntdelbutton:hover,.tagsdiv .ntdelbutton:focus-visible{color:#d63638}
.tagsdiv .wp-tags-autocomplete{position:absolute;z-index:10000;max-width:100%;max-height:260px;overflow:auto;border:1px solid #4f94d4;background:#fff;box-shadow:0 1px 2px rgba(79,148,212,.8)}
.tagsdiv .wp-tags-autocomplete li{margin:0;padding:4px 10px;overflow-wrap:anywhere;cursor:pointer}
.tagsdiv .wp-tags-autocomplete [aria-selected=true]{background:var(--wp-highlight,#3858e9);color:#fff}
.tagsdiv .the-tagcloud{margin:5px 0 10px;padding:8px;border:1px solid #dcdcde;line-height:1.2}
.tagsdiv .the-tagcloud li{display:inline-block;margin:0 5px 0 0}
.tagsdiv [hidden]{display:none}
`;

function style() {
    if (document.getElementById('admin-fields-style')) return;
    const sheet = document.createElement('style');
    sheet.id = 'admin-fields-style';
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

/** The parts of a value that is a list, as the server writes one: separated by commas. */
const split = (value: string) => value.split(',').map((part) => part.trim()).filter((part) => part !== '');

/** Which element says what the field is about, and what is wrong with it. */
function described(made: HTMLElement, { describedBy, invalid }: { describedBy?: string; invalid: boolean }) {
    if (describedBy) made.setAttribute('aria-describedby', describedBy);
    if (invalid) made.setAttribute('aria-invalid', 'true');
}

/** A choice of a list of tick boxes: its value, its label and how deep in the tree it stands. */
export type Choice = [value: string, label: string, depth: number];

/** Where a tree of tick boxes adds a choice, for whoever may: a record of the resource `to`. */
interface Adds {
    to: string;
    /** The keys of the fields a new record is named in, and says in what it is under. */
    name: string;
    parent?: string;
    /** How many levels deep one may stand. A choice at the last is no parent. */
    levels?: number;
    /** What one is called: "Category". */
    noun: string;
}

/** How long the box waits to hear that a choice was added, in milliseconds. */
const UNHEARD = 30_000;

const SIGNED_OUT = 'You are signed out. Sign in again in another tab, then add it here.';
const NOT_ALLOWED = 'Sorry, you are not allowed to add this.';

const UNKNOWN =
    "It can't be told whether that was added. Save this form, open it again, and look for it in this list before you add it again.";

/** What a server says of a record it was sent: the new one's id, or what is wrong, by the field it is about. */
async function add(address: string, values: Record<string, string>): Promise<{ id: string } | { errors: Record<string, string> }> {
    try {
        const response = await fetch(address, {
            method: 'POST',
            signal: AbortSignal.timeout(UNHEARD),
            credentials: 'same-origin',
            headers: {
                Accept: 'application/json',
                'Content-Type': 'application/json',
                'X-Requested-With': 'XMLHttpRequest',
                'X-XSRF-TOKEN': token(),
            },
            body: JSON.stringify({ values }),
        });
        // Where a browser doesn't say that a request comes from the site's own page, the session's token says it, and
        // a session that ended is found out by that: a 403 of its own, which the header tells from the other.
        if (response.status === 401 || response.headers.has('X-CSRF-Error')) return { errors: { '': SIGNED_OUT } };
        if (response.status === 403) return { errors: { '': NOT_ALLOWED } };
        const answer = (await response.json()) as { id?: unknown; errors?: Record<string, string[]> };
        if (response.status === 201 && typeof answer.id === 'string') return { id: answer.id };
        if (response.status === 422 && answer.errors) {
            return { errors: Object.fromEntries(Object.entries(answer.errors).map(([key, said]) => [key, said.join(' ')])) };
        }
    } catch {
        // No answer, or one that can't be read, says neither that it was added nor that it wasn't.
    }

    return { errors: { '': UNKNOWN } };
}

/**
 * "+ Add Category", as WordPress has it under its box of categories: a link that opens a name and a list of what the
 * new one may be under. `added` is told of each that was added, with what it is under.
 */
function adder(id: string, address: string, adds: Adds, choices: Choice[], added: (choice: Choice, parent: string) => void): HTMLElement {
    const { noun } = adds;
    const naming = `New ${noun} Name`;
    const name = element('input', { type: 'text', 'aria-label': naming, placeholder: naming, autocomplete: 'off' });
    const parent = element('select', { 'aria-label': `Parent ${noun}` }, element('option', { value: '' }, `— Parent ${noun} —`));
    const depths = new Map(choices.map(([value, , depth]) => [value, depth]));
    // Offered after the choice it stands under, and none that nothing can stand under.
    const offer = ([value, label, depth]: Choice, after: Element) => {
        if (depth + 1 >= (adds.levels ?? Infinity)) return after;
        const made = element('option', { value }, '\u00a0'.repeat(depth * 3) + label);
        after.after(made);

        return made;
    };
    choices.reduce((after, choice) => offer(choice, after), parent.firstElementChild!);
    const button = element('button', { type: 'button', class: 'button' }, `Add ${noun}`);
    const said = element('span', { class: 'screen-reader-text', 'aria-live': 'polite' });
    const wrong = element('p', { id: `${id}-error`, class: 'field-error', role: 'alert' });
    const open = element('div', { id, hidden: '' }, name, ...(adds.parent ? [parent] : []), button, said);
    const link = element('button', { type: 'button', class: 'button-link', 'aria-expanded': 'false', 'aria-controls': id }, `+ Add ${noun}`);
    const root = element('div', { class: 'category-adder' }, link, open);

    const refused = (errors: Record<string, string>) => {
        const about = errors[adds.name] ? name : adds.parent && errors[adds.parent] ? parent : button;
        wrong.textContent = Object.values(errors).join(' ');
        about.after(wrong);
        about.setAttribute('aria-describedby', wrong.id);
        if (about !== button) about.setAttribute('aria-invalid', 'true');

        return about;
    };
    let busy = false;
    const send = async () => {
        if (busy) return;
        busy = true;
        button.classList.add('disabled');
        const [typed, above] = [name.value.trim(), parent.selectedOptions[0]!];
        const answer = await add(address, { [adds.name]: typed, ...(adds.parent && { [adds.parent]: above.value }) });
        busy = false;
        button.classList.remove('disabled');
        wrong.remove();
        for (const one of [name, parent, button]) for (const stale of ['aria-invalid', 'aria-describedby']) one.removeAttribute(stale);
        // Whoever went on to another field meanwhile is left there. In Safari a button that is clicked takes no focus:
        // it goes to what the button stands in.
        const at = document.activeElement;
        const here = !at || at.contains(open) || open.contains(at);
        if ('errors' in answer) {
            const about = refused(answer.errors);
            if (here) about.focus();
            return;
        }
        const depth = above.value ? (depths.get(above.value) ?? 0) + 1 : 0;
        const made: Choice = [answer.id, typed, depth];
        depths.set(answer.id, depth);
        offer(made, above);
        name.value = parent.value = '';
        said.textContent = `${noun} added: ${typed}.`;
        if (here) name.focus();
        added(made, above.value);
    };
    button.addEventListener('click', send);
    name.addEventListener('keydown', (event) => {
        if (event.key !== 'Enter' || event.isComposing) return;
        event.preventDefault();
        void send();
    });
    link.addEventListener('click', () => {
        open.hidden = !open.hidden;
        link.setAttribute('aria-expanded', String(!open.hidden));
        if (!open.hidden) name.focus();
    });

    return root;
}

/**
 * A tree of tick boxes. As in WordPress, what is ticked when the form opens stands first, as a tree of its own, where it
 * is seen without looking for it. The field's value is the ticked choices' values.
 */
export function checklist(host: HTMLElement, options: FieldOptions<Choice[]> & { adds?: Adds }): Mounted {
    style();
    const ticked = new Set(split(options.value));
    const root = element('ul', { id: options.id, class: 'categorychecklist', role: 'group', 'aria-label': options.label });
    described(root, options);
    const rows = new Map<string, HTMLLIElement>();
    const row = ([value, label]: Choice) => {
        const box = element('input', { type: 'checkbox', value });
        box.checked = ticked.has(value);
        box.disabled = options.disabled;
        const made = element('li', {}, element('label', { class: 'selectit' }, box, ` ${label}`));
        rows.set(value, made);

        return made;
    };
    /** The list of what stands under a choice, or of what stands under none. */
    const under = (parent?: HTMLLIElement) =>
        parent ? (parent.querySelector('ul') ?? parent.appendChild(element('ul', { class: 'children' }))) : root;
    for (const first of [true, false]) {
        // What the next choice can stand under, from the outermost in, each with how deep it is in the whole tree.
        const above: [depth: number, row: HTMLLIElement][] = [];
        for (const choice of options.options) {
            while (above.length && above.at(-1)![0] >= choice[2]) above.pop();
            // What stands under a choice of the other tree moves up to where that one stood.
            if (ticked.has(choice[0]) !== first) continue;
            const made = row(choice);
            under(above.at(-1)?.[1]).append(made);
            above.push([choice[2], made]);
        }
    }
    const changed = () => {
        options.onChange(Array.from(root.querySelectorAll<HTMLInputElement>('input:checked'), (box) => box.value).join(','));
    };
    root.addEventListener('change', changed);
    host.append(root);
    const { adds } = options;
    if (adds) {
        host.append(
            adder(`${options.id}-adder`, `${options.root}/${adds.to}`, adds, options.options, (choice, parent) => {
                // The form was drawn again while the answer was on its way: this tree is no part of it any more.
                if (!root.isConnected) return;
                ticked.add(choice[0]);
                const made = row(choice);
                under(rows.get(parent)).prepend(made);
                made.scrollIntoView({ block: 'nearest' });
                changed();
            }),
        );
    }

    return { destroy: () => host.replaceChildren() };
}

/** Where a tag box asks for names, and the most of them a value takes. */
export interface Names {
    from: string;
    most: number;
}

/** How long the box waits after the last key before it asks for names, in milliseconds, and the least it asks with. */
const WAIT = 250;
const LEAST = 2;

/** The names an address answers with, each with how many records it is on, or null when the answer is something else. */
async function names(from: string, signal: AbortSignal): Promise<[string, number][] | null> {
    const response = await fetch(from, {
        signal,
        credentials: 'same-origin',
        headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
    });
    const answer: unknown = response.ok ? await response.json() : null;
    const pair = (one: unknown): one is [string, number] =>
        Array.isArray(one) && one.length === 2 && typeof one[0] === 'string' && typeof one[1] === 'number';

    return Array.isArray(answer) && answer.every(pair) ? answer : null;
}

const FAILED = 'The tags could not be looked up. Reload the page and try again.';

/**
 * A box of tags: each is typed, or chosen from the names that begin or hold what was typed, or from those used most.
 * The field's value is the names, separated by commas, and what is still being typed is part of it: whoever types a
 * last tag and saves has it saved, as in WordPress.
 */
export function tags(host: HTMLElement, options: FieldOptions<Names>): Mounted {
    style();
    const { id, disabled } = options;
    const chosen = split(options.value);
    const control = new AbortController();
    const list = element('ul', { class: 'tagchecklist', role: 'list', 'aria-label': options.label });
    const said = element('span', { class: 'screen-reader-text', 'aria-live': 'polite' });
    const root = element('div', { class: 'tagsdiv' });
    const draw = () => {
        list.replaceChildren(
            ...chosen.map((name) => {
                const made = element('li', {}, element('span', {}, name));
                if (disabled) return made;
                const remove = element(
                    'button',
                    { type: 'button', class: 'ntdelbutton' },
                    element('span', { 'aria-hidden': 'true' }, '\u00d7'),
                    element('span', { class: 'screen-reader-text' }, `Remove term: ${name}`),
                );
                remove.addEventListener('click', () => {
                    chosen.splice(chosen.indexOf(name), 1);
                    changed('Term removed.');
                    input.focus();
                });
                made.prepend(remove);
                return made;
            }),
        );
    };
    draw();
    host.append(root);
    if (disabled) {
        root.append(list);
        return { destroy: () => root.remove() };
    }

    const { most } = options.options;
    const from = `${options.root}/${options.options.from}`;
    const input = element('input', {
        id,
        type: 'text',
        class: 'newtag form-input-tip',
        autocomplete: 'off',
        role: 'combobox',
        'aria-autocomplete': 'list',
        'aria-expanded': 'false',
        'aria-controls': `${id}-found`,
    });
    described(input, { ...options, describedBy: [options.describedBy, `${id}-how`].filter(Boolean).join(' ') });
    const add = element('button', { type: 'button', class: 'button tagadd' }, 'Add');
    const found = element('ul', { id: `${id}-found`, class: 'wp-tags-autocomplete', role: 'listbox', 'aria-label': options.label });
    const cloud = element('div', { class: 'the-tagcloud', id: `${id}-most` });
    const link = element(
        'button',
        { type: 'button', class: 'button-link tagcloud-link', 'aria-expanded': 'false', 'aria-controls': `${id}-most` },
        'Choose from the most used tags',
    );
    found.hidden = cloud.hidden = true;
    root.append(
        element('div', { class: 'ajaxtag' }, input, add),
        found,
        element('p', { class: 'howto', id: `${id}-how` }, 'Separate tags with commas'),
        list,
        element('p', {}, link),
        cloud,
        said,
    );

    /** Tells the form what the box holds, and whoever can't see it what happened. */
    const changed = (happened?: string) => {
        if (happened) {
            draw();
            said.textContent = happened;
        }
        options.onChange([...new Set([...chosen, ...split(input.value)])].join(', '));
    };
    const put = (typed: string[]) => {
        const fresh = typed.filter((name, index) => !chosen.includes(name) && typed.indexOf(name) === index);
        const room = fresh.slice(0, Math.max(0, most - chosen.length));
        chosen.push(...room);
        if (fresh.length === 0) changed();
        else changed(room.length < fresh.length ? `At most ${most} can be added.` : 'Term added.');
    };

    // Each question has a number: only the newest one's answer is shown, whenever the others arrive.
    let turn = 0;
    let waiting: number | undefined;
    let active = -1;
    const mark = (index: number) => {
        active = index;
        Array.from(found.children).forEach((one, at) => one.setAttribute('aria-selected', String(at === index)));
        const one = found.children[index];
        if (one) input.setAttribute('aria-activedescendant', one.id);
        else input.removeAttribute('aria-activedescendant');
        one?.scrollIntoView({ block: 'nearest' });
    };
    const close = () => {
        turn += 1;
        window.clearTimeout(waiting);
        found.hidden = true;
        found.replaceChildren();
        input.setAttribute('aria-expanded', 'false');
        mark(-1);
    };
    const choose = (name: string) => {
        input.value = '';
        close();
        put([name]);
        input.focus();
    };
    const look = async (text: string) => {
        const mine = ++turn;
        const asked = new URLSearchParams({ lookup: options.key, s: text });
        const answer = await names(`${from}?${asked}`, control.signal).catch(() => null);
        if (mine !== turn) return;
        close();
        if (!answer || answer.length === 0) {
            said.textContent = answer ? 'No results found.' : FAILED;
            return;
        }
        found.append(
            ...answer.map(([name], index) => {
                const one = element('li', { id: `${id}-found-${index}`, role: 'option', 'aria-selected': 'false' }, name);
                // The box keeps the keyboard while a name is clicked.
                one.addEventListener('mousedown', (event) => event.preventDefault());
                one.addEventListener('click', () => choose(name));
                return one;
            }),
        );
        found.hidden = false;
        input.setAttribute('aria-expanded', 'true');
        said.textContent =
            answer.length === 1
                ? '1 result found. Use up and down arrow keys to navigate.'
                : `${answer.length} results found. Use up and down arrow keys to navigate.`;
    };

    input.addEventListener('input', (event) => {
        // A comma ends a name. While a character is being composed the text isn't what is meant yet.
        const parts = input.value.split(',');
        if (parts.length > 1 && !(event as InputEvent).isComposing) {
            input.value = parts.pop()!.trimStart();
            put(split(parts.join(',')));
        } else changed();
        close();
        const text = input.value.trim();
        if (text.length >= LEAST) waiting = window.setTimeout(() => void look(text), WAIT);
    });
    const flush = () => {
        const typed = split(input.value);
        input.value = '';
        close();
        if (typed.length > 0) put(typed);
        input.focus();
    };
    input.addEventListener('keydown', (event) => {
        const many = found.children.length;
        const at = found.children[active];
        if (event.isComposing) return;
        if (event.key === 'Enter' || (event.key === 'Tab' && at)) {
            // Enter adds the tag. It doesn't save the form the box stands in.
            event.preventDefault();
            if (at) choose(at.textContent ?? '');
            else flush();
        } else if (many > 0 && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
            event.preventDefault();
            // Past the last and before the first is the box itself, with nothing chosen.
            const next = active + (event.key === 'ArrowDown' ? 1 : -1);
            mark(next < -1 ? many - 1 : next >= many ? -1 : next);
        } else if (event.key === 'Escape' && many > 0) {
            event.stopPropagation();
            close();
        }
    });
    input.addEventListener('blur', close);
    add.addEventListener('click', flush);

    let asked = false;
    link.addEventListener('click', async () => {
        cloud.hidden = !cloud.hidden;
        link.setAttribute('aria-expanded', String(!cloud.hidden));
        if (asked) return;
        asked = true;
        const answer = await names(from, control.signal).catch(() => null);
        if (!answer || answer.length === 0) {
            cloud.replaceChildren(answer ? 'No tags found!' : FAILED);
            asked = answer !== null;
            return;
        }
        const counts = answer.map(([, count]) => count);
        const least = Math.min(...counts);
        const spread = Math.max(...counts) - least || 1;
        cloud.replaceChildren(
            element(
                'ul',
                { class: 'wp-tag-cloud', role: 'list' },
                ...answer.map(([name, count]) => {
                    const one = element('button', { type: 'button', class: 'button-link' }, name);
                    // As large as it is used, between WordPress's own smallest and largest.
                    one.style.fontSize = `${8 + ((count - least) * 14) / spread}pt`;
                    one.addEventListener('click', () => put([name]));
                    return element('li', {}, one);
                }),
            ),
        );
    });

    return {
        destroy: () => {
            window.clearTimeout(waiting);
            control.abort();
            root.remove();
        },
    };
}
