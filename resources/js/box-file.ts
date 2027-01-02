// A field that takes a file of the library, outside the admin's own script: in a package's box on another package's form,
// where it is in dist/box-files.js alone (see box.ts), and on a settings screen (see settings-fields.ts).
//
// The file is shown and chosen by the script that does so for the form's own files, dist/media.js. It is fetched from the
// address that a form names it by, so a page has it once.

import { element, row, type Drawn } from './drawn';
import type { Attachment, FormField, Library } from './types';

/** The files that were chosen on this page, by their ids: a form may be drawn again before the server has heard of them. */
const chosen = new Map<string, Attachment>();

interface Media {
    field(host: HTMLElement, options: object): void;
}

/**
 * The field, with the file that it holds and the buttons that choose another and take it off. `shown` is the file that the
 * server says it holds.
 */
export function ofTheLibrary(field: FormField, id: string, value: string, library: Library, shown?: Attachment): Drawn {
    let held = value;
    // It has no name of its own: what the library's script draws in it has the field's.
    const root = element('fieldset', { id, class: 'panel-choices' });
    void (import(/* @vite-ignore */ library.src) as Promise<Media>)
        .then((media) =>
            media.field(root, {
                ...field,
                id: `${id}-file`,
                value,
                attachment: shown ?? chosen.get(value),
                library,
                onChange(now: string, file?: Attachment) {
                    held = now;
                    if (file) chosen.set(now, file);
                    root.dispatchEvent(new Event('change', { bubbles: true }));
                },
            }),
        )
        // Without it the field shows nothing, and says what it held.
        .catch(() => undefined);

    return row(field.label, field.required && !field.disabled, field.help, id, { root, value: () => held });
}
