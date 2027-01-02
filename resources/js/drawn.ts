// A field of a package's as it is drawn outside the admin's own script: its label, what it is filled in with, its help
// and a place for what is wrong. The files that draw sections, settings screens and boxes each have it built in.

import { picked } from './color';
import { digits } from './digits';
import type { FormField } from './types';

export function element<K extends keyof HTMLElementTagNameMap>(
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
export function own(record: Record<string, string>, key: string) {
    return Object.hasOwn(record, key) ? record[key]! : '';
}

/** A field as it is drawn: its row of a form table, what it holds, and a place for what is wrong with it. */
export interface Drawn {
    row: HTMLElement;
    /** What it is filled in with, without its label and all that is said of it. */
    root: HTMLElement;
    /** Whether it holds a password, whose value is a JSON string. */
    secret: boolean;
    /** Whether nobody touched it, for a field that isn't sent then: the server takes it for what it has. */
    isLeftOut?(): boolean;
    value(): string;
    says(problem: string): void;
    focus(): void;
    clear(): void;
}

/** One row of a form table: the label at the left, the control at the right. */
export function line(label: Node | string, ...control: (Node | string)[]): HTMLElement {
    return element('tr', {}, element('th', { scope: 'row' }, label), element('td', {}, ...control));
}

/** What a field is filled in with, what stands beside that, and how to read and empty it. */
interface Control {
    root: HTMLElement;
    beside?: HTMLElement;
    value(): string;
    clear?(): void;
}

/** A box for a colour, and the browser's own picker beside it. Each follows the other. */
function color(field: FormField, id: string, value: string): Control {
    const box = element('input', { id, size: '9', maxlength: String(field.max), autocomplete: 'off', spellcheck: 'false' });
    const picker = element('input', { type: 'color', 'aria-label': `Pick ${field.label}` });
    picker.disabled = field.disabled;
    const follow = () => {
        const { value, isNone } = picked(box.value);
        picker.value = value;
        picker.classList.toggle('is-none', isNone);
    };
    box.value = value;
    follow();
    box.addEventListener('input', follow);
    picker.addEventListener('input', () => {
        box.value = picker.value;
        follow();
    });

    return { root: box, beside: picker, value: () => box.value };
}

/** The box, the boxes or the list for a field of its type. */
function control(field: FormField, id: string, value: string): Control {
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
    if (field.type === 'color') return color(field, id, value);
    if (field.type === 'textarea') {
        const box = element('textarea', { id, class: 'large-text', rows: '5', maxlength: String(field.max) });
        box.value = value;

        return { root: box, value: () => box.value };
    }
    const secret = field.type === 'password';
    const number = digits(field);
    const box = element('input', {
        id,
        class: number?.width ?? 'regular-text',
        type: number ? 'text' : field.type === 'datetime' ? 'datetime-local' : field.type,
        maxlength: String(field.max),
        autocomplete: secret ? 'new-password' : 'off',
        ...(number && { inputmode: number.keys }),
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
export function row(label: string, required: boolean, help: string | null, id: string, made: Control): Drawn {
    const { root, beside } = made;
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
        row: line(name, root, ...(beside ? [beside] : []), wrong, ...under),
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

export function drawn(field: FormField, id: string, value: string): Drawn {
    const made = control(field, id, value);
    if (field.disabled) (made.root as HTMLInputElement).disabled = true;

    return row(field.label, field.required && !field.disabled, field.help, id, made);
}
