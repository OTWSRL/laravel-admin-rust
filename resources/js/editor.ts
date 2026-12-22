// The editor for formatted text: WordPress's classic editor, on TinyMCE, with its Visual and Text tabs.
//
// This file is built on its own, as dist/editor.js, with TinyMCE inside it, and a page fetches it only when its
// form has a field of formatted text. It has no part of the admin's script in it and the admin's script has no
// part of it: the page hands it an element and a value, and is told the HTML whenever it changes.
//
// TinyMCE is licensed under the GNU General Public License, version 2 or later, and so is this file.
//
// Nothing here is what keeps a page safe. What is saved is the server's to judge: it stores the HTML of someone
// who holds `unfiltered_html` as they wrote it, and filters everyone else's.
import tinymce, { type Editor } from 'tinymce';
import 'tinymce/models/dom';
import 'tinymce/themes/silver';
import 'tinymce/icons/default';
import 'tinymce/skins/ui/oxide/skin.js';
import 'tinymce/skins/ui/oxide/content.js';
import 'tinymce/skins/content/default/content.js';
import 'tinymce/plugins/link';
import 'tinymce/plugins/lists';
import 'tinymce/plugins/image';

export interface Options {
    /** The field's id: the Text tab's box carries it, so the field's label leads there. */
    id: string;
    /** The field's label, read out for the Visual tab's box. */
    label: string;
    /** The HTML to start with. */
    value: string;
    disabled: boolean;
    invalid: boolean;
    describedBy?: string;
    /** Whether what this person saves is filtered: they don't hold `unfiltered_html`. */
    filtered: boolean;
    /**
     * Where the cursor stood in the plain box, when the person was already writing there as the editor came.
     * The editor then opens on its Text tab with the cursor in the same place, and nothing they typed is read
     * as anything but what they typed.
     */
    writing?: { start: number; end: number };
    /** Told the HTML after every change the person makes. Empty text is the empty string. */
    onChange(html: string): void;
}

export interface Mounted {
    /** Marks the field as having a problem, or not. */
    invalid(invalid: boolean): void;
    destroy(): void;
}

const STYLE = `
.otw-editor{max-width:900px}
.otw-editor-tabs{display:flex;justify-content:flex-end;gap:4px}
.otw-editor-tab{margin:0;padding:3px 10px 4px;border:1px solid #dcdcde;border-bottom:0;background:#f0f0f1;color:#646970;font-size:13px;line-height:1.46;cursor:pointer}
.otw-editor-tab[aria-selected=true]{background:#f6f7f7;color:#50575e;border-bottom:1px solid #f6f7f7;margin-bottom:-1px}
.otw-editor-box{border:1px solid #dcdcde;background:#fff}
.otw-editor-box.is-invalid{border-color:#d63638}
.otw-editor-box .tox-tinymce{border:0;border-radius:0}
.otw-editor-note{margin:0;padding:6px 10px;border-bottom:1px solid #dcdcde;background:#fcf9e8;color:#50575e;font-size:13px;line-height:1.5}
.otw-editor-source{display:block;width:100%;min-height:420px;margin:0;padding:10px;border:0;box-shadow:none;border-radius:0;font:13px/1.5 Consolas,Monaco,monospace;resize:vertical}
.otw-editor-filtered{margin:6px 0 0;color:#646970;font-size:13px}
.otw-editor [hidden]{display:none!important}
`;

/** How the text looks in the Visual tab: as WordPress's classic editor shows it. */
const CONTENT_STYLE =
    'body{margin:10px 14px;font-family:Georgia,"Times New Roman","Bitstream Charter",Times,serif;font-size:16px;line-height:1.5;color:#1d2327}' +
    'img{max-width:100%;height:auto}';

function style() {
    if (document.getElementById('otw-editor-style')) return;
    const sheet = document.createElement('style');
    sheet.id = 'otw-editor-style';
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
 * Whether the HTML holds what the Visual tab doesn't keep as it is: scripts, styles, embeds, forms and handlers
 * on elements. Such a text opens on the Text tab, and the Visual tab says so before anything is typed there.
 */
function code(html: string): boolean {
    return /<(script|style|iframe|object|embed|form|input|button|select|textarea|svg|math|link|meta|video|audio|canvas|noscript|template)\b|\son[a-z]+\s*=/i.test(
        html,
    );
}

/** Puts the editor into `host`. */
export function mount(host: HTMLElement, options: Options): Mounted {
    style();
    const visualTab = element('button', { type: 'button', class: 'otw-editor-tab', role: 'tab' }, 'Visual');
    const textTab = element('button', { type: 'button', class: 'otw-editor-tab', role: 'tab' }, 'Text');
    const note = element(
        'p',
        { class: 'otw-editor-note', hidden: '' },
        'This text has code in it (a script, a style, an embed, a form or a handler) that the Visual editor doesn’t keep as it is. ' +
            'Change the text here and that code is removed or changed; change it in the Text tab and it stays.',
    );
    const target = element('textarea', { 'aria-hidden': 'true', tabindex: '-1' });
    const visual = element('div', { class: 'otw-editor-visual' }, note, target);
    const source = element('textarea', {
        class: 'otw-editor-source',
        id: options.id,
        spellcheck: 'false',
        ...(options.describedBy ? { 'aria-describedby': options.describedBy } : {}),
    });
    const box = element('div', { class: 'otw-editor-box' }, visual, source);
    const wrap = element(
        'div',
        { class: 'otw-editor' },
        element('div', { class: 'otw-editor-tabs', role: 'tablist', 'aria-label': `${options.label} editor` }, visualTab, textTab),
        box,
    );
    if (options.filtered) {
        wrap.append(
            element(
                'p',
                { class: 'otw-editor-filtered' },
                'Scripts, styles, embeds and anything else your role may not save are removed when you save.',
            ),
        );
    }

    // The text as it will be saved. It changes only when the person changes it: a text that is opened, looked
    // at in both tabs and saved is saved as it was, to the character.
    let text = options.value;
    let tab: 'visual' | 'text' = options.writing || code(text) ? 'text' : 'visual';
    let editor: Editor | null = null;
    // What the Visual tab was last given. It is given the text again only when the Text tab changed it.
    let given: string | null = null;
    let giving = false;
    let gone = false;

    source.value = text;
    source.disabled = options.disabled;
    box.classList.toggle('is-invalid', options.invalid);

    /** Hands the Visual tab the text, when it doesn't have it yet. */
    function give() {
        if (!editor || given === text) return;
        giving = true;
        editor.resetContent(text);
        giving = false;
        given = text;
    }

    function show(next: 'visual' | 'text') {
        tab = next;
        visualTab.setAttribute('aria-selected', String(tab === 'visual'));
        textTab.setAttribute('aria-selected', String(tab === 'text'));
        visual.hidden = tab !== 'visual';
        source.hidden = tab !== 'text';
        if (tab === 'visual') {
            note.hidden = !code(text);
            give();
        } else {
            source.value = text;
        }
    }

    visualTab.addEventListener('click', () => {
        show('visual');
        editor?.focus();
    });
    textTab.addEventListener('click', () => {
        show('text');
        source.focus();
    });
    source.addEventListener('input', () => {
        text = source.value;
        options.onChange(text);
    });

    host.replaceChildren(wrap);
    show(tab);
    if (options.writing) {
        source.focus();
        source.setSelectionRange(options.writing.start, options.writing.end);
    }

    void tinymce
        .init({
            target,
            license_key: 'gpl',
            // The skin and the content's styles are inside this file.
            skin_url: 'default',
            content_css: 'default',
            content_style: CONTENT_STYLE,
            menubar: false,
            branding: false,
            promotion: false,
            elementpath: false,
            contextmenu: false,
            height: 420,
            min_height: 240,
            resize: true,
            toolbar_mode: 'wrap',
            plugins: 'link lists image',
            toolbar:
                'blocks | bold italic underline strikethrough | bullist numlist blockquote | alignleft aligncenter alignright | link unlink image hr | removeformat | undo redo',
            block_formats:
                'Paragraph=p; Heading 1=h1; Heading 2=h2; Heading 3=h3; Heading 4=h4; Heading 5=h5; Heading 6=h6; Preformatted=pre',
            // Underlined text as the element of that name, which the server's filter keeps.
            formats: { underline: { inline: 'u' } },
            // Addresses and characters are written as they were typed.
            convert_urls: false,
            entity_encoding: 'raw',
            browser_spellcheck: true,
            // A picture is named by its address. Nothing is uploaded, and a pasted picture isn't turned into text.
            paste_data_images: false,
            automatic_uploads: false,
            image_uploadtab: false,
            readonly: options.disabled,
            iframe_aria_text: options.label,
            setup(made) {
                // Only what the person does in the Visual tab is a change. Being handed the text is not.
                made.on('input change undo redo ExecCommand', () => {
                    if (giving || tab !== 'visual' || !made.isDirty()) return;
                    const html = made.getContent();
                    if (html === text) return;
                    text = html;
                    given = html;
                    options.onChange(text);
                });
            },
        })
        .then(([made]) => {
            if (!made) return;
            if (gone) {
                made.remove();
                return;
            }
            editor = made;
            if (tab === 'visual') give();
        });

    return {
        invalid(invalid) {
            box.classList.toggle('is-invalid', invalid);
        },
        destroy() {
            gone = true;
            editor?.remove();
            editor = null;
            wrap.remove();
        },
    };
}
