// The box a package has on the form of another package's record: its fields, drawn from what the server says of them.
//
// This file is built on its own, and only a form that has such a box fetches it. It is built twice: as dist/box.js, and
// as dist/box-files.js for a box with a field that takes a file of the library, so that no other box pays for that. To
// the form the box is one field, whose value is what stands in the box as JSON, and empty for as long as nobody has
// changed anything in it: then the server stores nothing for it. What is wrong with a field in it comes with the form's
// other problems.
//
// Nothing here is what keeps a site safe: who may see the box and what a value may be are the server's to judge. All
// that a package says is drawn as text.

import { ofTheLibrary } from './box-file';
import { drawn, element, own, type Drawn } from './drawn';
import type { FormField, Library } from './types';
import { holds } from './when';

/** Whether this is dist/box-files.js. The build says so, and leaves out of dist/box.js all that is for files. */
declare const WITH_FILES: boolean;

export interface Options {
    id: string;
    key: string;
    label: string;
    /** What was typed, as JSON, or empty. */
    value: string;
    /** None when the package didn't say what is in the box. */
    fields: FormField[];
    /** What the fields hold on the server. */
    first: Record<string, string>;
    place: string;
    /** The admin's library, for a box with a field that takes a file of it. */
    files?: Library;
    /** Whether the form's earlier versions, autosaves and previews are without it. */
    apart?: boolean;
    /** What is wrong with the whole form, by field. */
    errors: Record<string, string>;
    invalid: boolean;
    describedBy?: string;
    onChange(value: string): void;
}

const STYLE = `
.cms-admin .package-box{margin:0;padding:0;border:0;min-width:0}
.cms-admin .package-box .form-table{margin-top:0}
.cms-admin .package-box tr[hidden]{display:none}
.cms-admin .package-box .panel-choices{margin:0;padding:0;border:0}
.cms-admin .package-box .panel-choices label{display:block;margin:0 0 6px}
.cms-admin .package-box.is-narrow :is(table,tbody,tr:not([hidden]),th,td){display:block;width:auto;padding:0}
.cms-admin .package-box.is-narrow th{padding:0 0 4px}
.cms-admin .package-box.is-narrow tr{margin:0 0 12px}
.cms-admin .package-box.is-narrow :is(input:not([type=checkbox]),select,textarea){width:100%;max-width:100%}
`;

function style() {
    if (document.getElementById('admin-box-style')) return;
    document.head.append(element('style', { id: 'admin-box-style' }, STYLE));
}

export function box(host: HTMLElement, first: Options) {
    style();
    let options = first;
    let fields = new Map<string, Drawn>();
    /** What the fields hold with nothing typed into them, as they say it themselves. */
    let untouched = '';
    /** What the form was told last. */
    let told = options.value;

    const says = () => JSON.stringify(Object.fromEntries([...fields].map(([key, field]) => [key, field.value()])));
    const problems = () => {
        for (const [key, field] of fields) field.says(own(options.errors, `${options.key}-${key}`));
    };
    /** Hides each field that is for another choice than the one that is made. */
    const show = () => {
        const showing = new Map<string, string>();
        for (const field of options.fields) {
            const made = fields.get(field.key);
            if (!made) continue;
            const shows = holds(field.when, showing);
            made.row.hidden = !shows;
            if (shows) showing.set(field.key, made.value());
        }
    };
    const draw = () => {
        const make = (values: Record<string, string>) => {
            /** The file that the server says a field holds, while it holds that one. */
            const shown = ({ key, attachment }: FormField) => (own(values, key) === own(options.first, key) ? attachment : undefined);
            fields = new Map(
                options.fields.map((field) => [
                    field.key,
                    WITH_FILES && field.type === 'attachment'
                        ? ofTheLibrary(field, `${options.id}-${field.key}`, own(values, field.key), options.files!, shown(field))
                        : drawn(field, `${options.id}-${field.key}`, own(values, field.key)),
                ]),
            );
        };
        make(options.first);
        untouched = says();
        told = options.value;
        if (told !== '') make({ ...options.first, ...(JSON.parse(told) as Record<string, string>) });
        const isWide = options.place === 'row' && host.closest('.postbox') !== null;
        const root = element('fieldset', { id: options.id, class: isWide ? 'package-box' : 'package-box is-narrow', 'aria-label': options.label });
        if (options.describedBy) root.setAttribute('aria-describedby', options.describedBy);
        if (options.fields.length > 0) {
            const rows = [...fields.values()].map(({ row }) => row);
            root.append(element('table', { class: 'form-table', role: 'presentation' }, element('tbody', {}, ...rows)));
        } else root.append(element('p', {}, "This box can't be shown right now. Everything else on this form can be saved without it."));
        if (options.apart && options.fields.length > 0) {
            root.append(element('p', { class: 'description' }, 'Revisions, autosaves and previews leave this box out.'));
        }
        const typed = () => {
            show();
            const now = says();
            told = now === untouched ? '' : now;
            options.onChange(told);
        };
        root.addEventListener('input', typed);
        root.addEventListener('change', typed);
        show();
        problems();
        host.replaceChildren(root);
    };
    draw();

    return {
        /** Called each time the form changes. */
        update(now: Options) {
            const isOther = now.fields !== options.fields || now.first !== options.first;
            options = now;
            // Somebody's words stay where they are, also when the form has become that of the draft an autosave made
            // of it. The form that adds a record beside its list is emptied once the record is there.
            if (now.value !== told || (isOther && told === '')) draw();
            else problems();
        },
        destroy: () => host.replaceChildren(),
    };
}
