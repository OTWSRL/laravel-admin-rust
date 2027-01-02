// A package's settings screen: its groups of fields, drawn from what the server says of them.
//
// It is built twice. It is in dist/panels.js with the other drawings of what packages add, and there without the two kinds of
// field that take more than a box: a choice that is searched for, and a file of the library (settings-fields.ts). A screen that
// has one of those is drawn by dist/settings.js, which is this file by itself with all kinds of field in it. So no other
// screen pays for them, and theirs is one file to fetch and not two.
//
// Nothing here is what keeps a site safe: who may see the screen and what a value may be are the server's to judge. All
// that a package says is drawn as text.

import { drawn, element, own, row, type Drawn } from './drawn';
import { notice, say, style, table, type Mounted, type Send } from './panel';
import { file, searched } from './settings-fields';
import type { FormField, Library, When } from './types';
import { holds } from './when';

/** Whether this is dist/settings.js. The build says so, and leaves out of dist/panels.js all that is for the two kinds. */
declare const WITH_ALL_FIELDS: boolean;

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
    /** The admin's library, for a screen with a file of it. */
    files?: Library;
    /** The fields that hold what this person isn't shown. */
    kept?: string[];
}

/** Their own password's place among what is wrong: no field of a screen can have this name. See `OWN_PASSWORD` in settings.rs. */
const OWN_PASSWORD = '_password';

/** A field as the screen in `options` has it. */
function made(field: FormField, { values, kept, action, files }: Settings): Drawn {
    const id = `field-${field.key}`;
    const value = own(values, field.key);
    if (WITH_ALL_FIELDS && field.type === 'lookup') return searched(field, id, value, kept?.includes(field.key) ?? false, action);
    if (WITH_ALL_FIELDS && field.type === 'attachment') return file(field, id, value, kept?.includes(field.key) ?? false, files!);

    return drawn(field, id, value);
}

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
        const { groups } = options;
        fields = new Map();
        top = element('div');
        const save = element('button', { type: 'submit', class: 'button button-primary' }, 'Save Changes');
        const form = element('form', { novalidate: '', 'data-words': '' });
        for (const { title, text, fields: inside } of groups) {
            const rows = inside.map(({ field }) => {
                const one = made(field, options);
                fields.set(field.key, one);

                return one.row;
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
                const one = fields.get(field.key)!;
                const shows = holds(when, showing);
                one.row.hidden = !shows;
                if (shows) showing.set(field.key, one.value());
            }
        };
        form.addEventListener('change', show);
        form.addEventListener('submit', (event) => {
            event.preventDefault();
            if (save.disabled) return;
            save.disabled = true;
            // What was wrong with it as it was last sent is said until it is sent again.
            options = { ...options, errors: {} };
            problems();
            const values = Object.fromEntries(
                [...fields]
                    .filter(([, field]) => field !== own_password && !(WITH_ALL_FIELDS && field.isLeftOut?.()))
                    .map(([key, field]) => [key, field.value()]),
            );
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
            // What was typed stays while the screen shows the settings it was typed over, and in a save that was refused, whatever
            // the settings are by then: it goes on with the mark of those it was typed over.
            const refused = now.action === options.action && Object.keys(now.errors).length > 0;
            const fresh = !refused && (now.seen !== options.seen || now.action !== options.action);
            options = refused ? { ...now, seen: options.seen } : now;
            if (fresh) draw();
            else problems();
        },
        destroy: () => host.replaceChildren(),
    };
}
