// The two kinds of field of a settings screen that take more than a box: a choice that is searched for, and a file of the
// library. They are in dist/settings.js alone: see settings.ts.
//
// Each save of a settings screen is one of all of it, and the server takes what isn't sent of these two for what it has. So a
// field that nobody touched isn't sent: what it holds may be more than this person is shown.
//
// Nothing here is what keeps a site safe. Who may search for what, and which file or choice may be stored, are the server's to
// judge. What it draws, it draws as text: no name is ever read as HTML.

import { ofTheLibrary } from './box-file';
import { element, row, type Drawn } from './drawn';
import { SEARCH_MAX, SEARCH_WAIT, choicesOf, saidOf, type Choice } from './search';
import type { FormField, Library } from './types';

/**
 * One of many choices, found by searching. The screen came with the first of them. What is typed into the box asks `at`, the
 * screen's own address, for others. The choice that is made stays on the list whatever is searched for next. `isKept` is for
 * a field that holds a choice this person isn't shown.
 */
export function searched(field: FormField, id: string, value: string, isKept: boolean, at: string): Drawn {
    const first = (field.options ?? []) as Choice[];
    const box = element('select', { id });
    const none = element('option', { value: '' }, '—');
    const kept = element('option', { value: '' }, "A choice that isn't in your list");
    let made = first.find(([option]) => option === value);
    let stays = isKept;
    const offer = (choices: Choice[]) => {
        const shown = made && !choices.some(([option]) => option === made![0]) ? [made, ...choices] : choices;
        box.replaceChildren(
            ...(isKept ? [kept] : []),
            ...(field.required && (made || isKept) ? [] : [none]),
            ...shown.map(([option, label]) => element('option', { value: option }, label)),
        );
        if (made) box.value = made[0];
        else (stays ? kept : none).selected = true;
    };
    offer(first);
    box.disabled = field.disabled;
    box.addEventListener('change', () => {
        const now = box.selectedOptions[0]!;
        stays = now === kept;
        made = stays || now === none ? undefined : [now.value, now.textContent];
    });

    // Read out when it changes.
    const said = element('span', { class: 'admin-lookup-said', 'aria-live': 'polite' });
    let waiting: number | undefined;
    /** The search that is on its way. Only the newest one's answer is shown, whenever the others arrive. */
    let flying: { wanted: string; stop: AbortController } | undefined;
    const ask = async (typed: string) => {
        window.clearTimeout(waiting);
        // No longer than the box takes, however the text got into it.
        const wanted = typed.trim().slice(0, SEARCH_MAX);
        // Enter just after the wait is over, say: the same would be asked twice. Or the screen was left.
        if (flying?.wanted === wanted || !box.isConnected) return;
        flying?.stop.abort();
        flying = undefined;
        if (wanted === '') {
            // An empty box shows what the screen came with.
            offer(first);
            said.textContent = '';
            return;
        }
        const mine = { wanted, stop: new AbortController() };
        flying = mine;
        const found = await fetch(`${at}?${new URLSearchParams({ lookup: field.key, s: wanted })}`, {
            signal: mine.stop.signal,
            credentials: 'same-origin',
            headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
        })
            .then(async (response) => (response.ok ? choicesOf(await response.json()) : null))
            .catch(() => null);
        if (flying !== mine) return;
        flying = undefined;
        if (found) offer(found);
        said.textContent = saidOf(found);
    };
    const search = element('input', {
        id: `${id}-search`,
        type: 'search',
        class: 'regular-text',
        placeholder: 'Search…',
        'aria-label': `Search ${field.label}`,
        'aria-controls': id,
        autocomplete: 'off',
        maxlength: String(SEARCH_MAX),
    });
    search.addEventListener('input', () => {
        window.clearTimeout(waiting);
        waiting = window.setTimeout(() => void ask(search.value), SEARCH_WAIT);
    });
    search.addEventListener('keydown', (event) => {
        // Enter searches at once. It doesn't save the screen the box stands on.
        if (event.key !== 'Enter' || event.isComposing) return;
        event.preventDefault();
        void ask(search.value);
    });

    const drawn = row(field.label, field.required && !field.disabled, field.help, id, { root: box, value: () => box.value });
    const both = element('span', { class: 'admin-lookup' });
    box.replaceWith(both);
    both.append(...(field.disabled ? [box] : [search, box, said]));

    return { ...drawn, isLeftOut: () => stays || (!isKept && box.value === value) };
}

/** What a file's field is told for the script that draws it, where its buttons say something else than the admin's. */
interface FileField extends FormField {
    pictures?: boolean;
    buttons?: [string, string, string];
}

/**
 * A file of the library, which the server says whose it is. `isKept` is for a field that holds one this person isn't shown:
 * that is said, and there is a way to take it off.
 */
export function file(field: FileField, id: string, value: string, isKept: boolean, library: Library): Drawn {
    const drawn = ofTheLibrary(field, id, value, library, field.attachment);
    const { root } = drawn;
    const focus = () => root.querySelector('button')?.focus();
    let isTouched = false;
    root.addEventListener('change', () => void (isTouched = true));
    if (isKept) {
        const what = field.pictures ? 'picture' : 'file';
        const note = element(
            'p',
            { class: 'description' },
            `The ${what} that was chosen here is gone, or it isn't shown to you. It stays until somebody chooses another or takes it off. `,
        );
        if (library.pick && !field.disabled) {
            const off = element('button', { type: 'button', class: 'button-link button-link-delete' }, field.buttons?.[2] ?? 'Remove');
            off.addEventListener('click', () => {
                root.dispatchEvent(new Event('change', { bubbles: true }));
                focus();
            });
            note.append(off);
        }
        root.after(note);
        root.addEventListener('change', () => note.remove());
    }

    return { ...drawn, focus, isLeftOut: () => !isTouched };
}
