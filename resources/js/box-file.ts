// A field that takes a file of the library, in a package's box on another package's form. It is in dist/box-files.js alone:
// see box.ts.
//
// The file is shown and chosen by the script that does so for the form's own files, dist/media.js. It is fetched from the
// address that a form names it by, so a page has it once.

import type { Options } from './box';
import { element, own, row, type Drawn } from './drawn';
import type { Attachment, FormField } from './types';

/** The files that were chosen on this page, by their ids: a box may be drawn again before the server has heard of them. */
const chosen = new Map<string, Attachment>();

interface Media {
    field(host: HTMLElement, options: object): void;
}

/** The field, with the file that it holds and the buttons that choose another and take it off. */
export function ofTheLibrary(field: FormField, value: string, box: Options): Drawn {
    const id = `${box.id}-${field.key}`;
    let held = value;
    // It has no name of its own: what the library's script draws in it has the field's.
    const root = element('fieldset', { id, class: 'panel-choices' });
    void (import(/* @vite-ignore */ box.files!.src) as Promise<Media>)
        .then((media) =>
            media.field(root, {
                ...field,
                id: `${id}-file`,
                value,
                attachment: chosen.get(value) ?? (value === own(box.first, field.key) ? field.attachment : undefined),
                library: box.files,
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
