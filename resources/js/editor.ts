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
import 'tinymce/plugins/wordcount';
import { addNotes, addSamples, addTables } from './blocks';
import { DASHICONS } from './dashicons';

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
    /**
     * Opens the admin's library for a file to put into the text, when there is one this person may choose from:
     * the editor then has WordPress's "Add Media" button. It resolves with the choice, or with nothing.
     */
    media?: () => Promise<unknown>;
    /** Told the HTML after every change the person makes. Empty text is the empty string. */
    onChange(html: string): void;
}

/** What the library hands back, as far as the editor reads it. Every part is checked before it is written. */
interface Chosen {
    id?: unknown;
    file?: { url?: unknown; name?: unknown; title?: unknown; picture?: unknown };
    size?: { name?: unknown; url?: unknown; width?: unknown; height?: unknown };
    align?: unknown;
    alt?: unknown;
}

/** Text as the value of a quoted attribute, or between tags. */
function escaped(value: string): string {
    return value.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

/** An address on the web or on this site, written as a path where it is this site's own. */
function webAddress(value: unknown): string {
    if (typeof value !== 'string' || value === '') return '';
    try {
        const read = new URL(value, window.location.href);
        if (read.protocol !== 'https:' && read.protocol !== 'http:') return '';
        return read.origin === window.location.origin ? read.pathname + read.search + read.hash : read.href;
    } catch {
        return '';
    }
}

/**
 * The HTML that puts a chosen file into a text, as WordPress writes it: a picture with its text, its size and
 * the classes that say how it is aligned, which size it is and which record it is; or, for any other file, a
 * link to it. Nothing of the choice is written but what it is checked to be.
 */
export function chosenHtml(chosen: Chosen): string {
    const file = chosen.file ?? {};
    const text = (value: unknown) => (typeof value === 'string' ? value : '');
    if (file.picture !== true) {
        const address = webAddress(file.url);
        return address ? `<a href="${escaped(address)}">${escaped(text(file.title) || text(file.name) || address)}</a>` : '';
    }
    const address = webAddress(chosen.size?.url) || webAddress(file.url);
    if (!address) return '';
    const align = ['left', 'center', 'right'].includes(text(chosen.align)) ? text(chosen.align) : 'none';
    const size = ['thumbnail', 'medium', 'large'].includes(text(chosen.size?.name)) ? text(chosen.size?.name) : 'full';
    const record = /^[0-9]{1,18}$/.test(text(chosen.id)) ? ` wp-image-${text(chosen.id)}` : '';
    const whole = (value: unknown) => (typeof value === 'number' && Number.isInteger(value) && value > 0 && value < 100000 ? value : 0);
    const [width, height] = [whole(chosen.size?.width), whole(chosen.size?.height)];
    const measures = width && height ? ` width="${width}" height="${height}"` : '';

    return `<img class="align${align} size-${size}${record}" src="${escaped(address)}" alt="${escaped(text(chosen.alt))}"${measures} />`;
}

export interface Mounted {
    /** Marks the field as having a problem, or not. */
    invalid(invalid: boolean): void;
    destroy(): void;
}

// WordPress's classic editor, in looks: the two tabs at the top right, the grey toolbar with its second row
// behind the last button, the buttons of the Text tab, and the line at the bottom with the path and the word
// count. The measures and colours are those of WordPress's own stylesheets (wp-includes/css/editor.css and its
// TinyMCE skin), laid over TinyMCE's.
const STYLE = `
.admin-editor{position:relative}
.admin-editor-tabs{display:flex;justify-content:flex-end;padding:0;min-height:31px;align-items:flex-end}
.admin-editor .button.admin-editor-media{display:inline-flex;align-items:center;gap:4px;margin:0 auto 4px 0;padding:0 7px 0 5px}
.admin-editor-media svg{width:18px;height:18px;fill:currentColor}
.admin-editor-tab{box-sizing:content-box;position:relative;top:1px;height:20px;margin:5px 0 0 5px;padding:3px 8px 4px;border:1px solid #dcdcde;border-radius:0;background:#f0f0f1;color:#646970;font-size:13px;line-height:1.46153846;cursor:pointer}
.admin-editor-tab:hover{background:#fff;color:#1d2327}
.admin-editor-tab[aria-selected=true]{background:#f6f7f7;color:#50575e;border-bottom-color:#f6f7f7}
.admin-editor-box{border:1px solid #dcdcde;background:#fff;box-shadow:0 1px 1px rgba(0,0,0,.04)}
.admin-editor-box.is-invalid{border-color:#d63638}
.admin-editor-note{margin:0;padding:6px 10px;border-bottom:1px solid #dcdcde;background:#fcf9e8;color:#50575e;font-size:13px;line-height:1.5}
.admin-editor-filtered{margin:6px 0 0;color:#646970;font-size:13px}
.admin-editor [hidden]{display:none!important}

.admin-editor .tox-tinymce{border:0;border-radius:0;box-shadow:none;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Oxygen-Sans,Ubuntu,Cantarell,"Helvetica Neue",sans-serif}
.admin-editor .tox .tox-editor-header{padding:0;border-bottom:1px solid #dcdcde;background:#f6f7f7;box-shadow:none;z-index:1}
.admin-editor .tox:not(.tox-tinymce-inline) .tox-editor-header{padding:0;box-shadow:none;border-bottom:1px solid #dcdcde}
.admin-editor .tox .tox-toolbar-overlord,.admin-editor .tox .tox-toolbar,.admin-editor .tox .tox-toolbar__primary,.admin-editor .tox .tox-toolbar__overflow{background:#f6f7f7;background-image:none}
.admin-editor .tox .tox-toolbar__primary{padding:3px 3px 0}
.admin-editor .tox .tox-toolbar-overlord>.tox-toolbar:last-child .tox-toolbar__primary,.admin-editor .tox .tox-toolbar-overlord>.tox-toolbar__primary{padding-bottom:3px}
.admin-editor .tox .tox-toolbar__group{padding:0;margin:0;border:0;flex-wrap:wrap}
.admin-editor .tox .tox-toolbar__group:not(:last-of-type){border-right:0}
.admin-editor .tox .tox-tbtn{box-sizing:border-box;width:30px;height:28px;margin:2px;padding:0;border:1px solid transparent;border-radius:2px;background:none;color:#50575e;cursor:pointer}
.admin-editor .tox .tox-tbtn svg{fill:#50575e}
.admin-editor .tox .tox-tbtn:hover,.admin-editor .tox .tox-tbtn:focus{border-color:#50575e;background:#f0f0f1;color:#1d2327;box-shadow:inset 0 1px 0 #fff,0 1px 0 rgba(0,0,0,.08)}
.admin-editor .tox .tox-tbtn:hover svg,.admin-editor .tox .tox-tbtn:focus svg{fill:#1d2327}
.admin-editor .tox .tox-tbtn--enabled,.admin-editor .tox .tox-tbtn--enabled:hover{border-color:#50575e;background:#f0f0f1;box-shadow:inset 0 2px 5px -3px rgba(0,0,0,.3)}
.admin-editor .tox .tox-tbtn--disabled svg,.admin-editor .tox .tox-tbtn--disabled:hover svg{fill:#a7aaad}
.admin-editor .tox .tox-tbtn--disabled:hover{border-color:transparent;background:none;box-shadow:none;cursor:default}
.admin-editor .tox .tox-tbtn--select{width:auto;min-width:112px;height:28px;margin:2px 6px 2px 2px;padding:0 0 0 8px;border:1px solid #dcdcde;border-radius:2px;background:#fff;color:#2c3338}
.admin-editor .tox .tox-tbtn--select:hover,.admin-editor .tox .tox-tbtn--select:focus{border-color:#8c8f94;background:#fff;box-shadow:none}
.admin-editor .tox .tox-tbtn--select .tox-tbtn__select-label{width:auto;min-width:74px;font-size:13px;font-weight:400;cursor:pointer}
.admin-editor .tox .tox-tbtn--bespoke{background:#fff}
.admin-editor .tox .tox-tbtn--select:not([data-mce-name=blocks]){min-width:0;width:44px;margin:2px;padding:0 2px;border-color:transparent;background:none}
.admin-editor .tox .tox-tbtn--select:enabled:not([data-mce-name=blocks]):hover,.admin-editor .tox .tox-tbtn--select:not([data-mce-name=blocks]):focus,.admin-editor .tox .tox-tbtn--select.tox-tbtn--enabled:not([data-mce-name=blocks]){border-color:#50575e;background:#f0f0f1}
.admin-editor .tox .tox-tbtn .tox-tbtn__select-chevron svg{fill:#50575e;transform:none}
.admin-editor .tox .tox-tbtn--select:disabled svg{fill:#a7aaad}
.admin-editor .tox .tox-split-button{margin:2px;border:1px solid transparent;border-radius:2px}
.admin-editor .tox .tox-split-button .tox-tbtn{margin:0;border:0}
.admin-editor .tox .tox-split-button:hover{border-color:#50575e;background:#f0f0f1;box-shadow:inset 0 1px 0 #fff,0 1px 0 rgba(0,0,0,.08)}
.admin-editor:not(.is-wide) .tox .tox-toolbar-overlord>.tox-toolbar:nth-child(n+2){display:none}
.admin-editor:not(.is-wide) .tox .tox-toolbar-overlord>.tox-toolbar:first-child .tox-toolbar__primary{padding-bottom:3px}
.admin-editor .tox .tox-edit-area::before{border:0}
.admin-editor .tox .tox-edit-area__iframe{background:#fff}
.admin-editor .tox .tox-statusbar{height:auto;min-height:24px;padding:0 10px;border-top:1px solid #dcdcde;background:#fff;color:#50575e;font-size:12px}
.admin-editor .tox .tox-statusbar__path-item,.admin-editor .tox .tox-statusbar__wordcount{color:#50575e;font-size:12px}
.admin-editor .tox .tox-statusbar__text-container{align-items:center}

.admin-quicktags{min-height:30px;padding:3px;border-bottom:1px solid #dcdcde;background:#f6f7f7}
.admin-quicktags button{display:inline-block;min-height:26px;margin:2px;padding:0 8px;border:1px solid #2271b1;border-radius:3px;background:#f6f7f7;color:#2271b1;font-size:11px;line-height:2.18181818;cursor:pointer;vertical-align:top}
.admin-quicktags button:hover{border-color:#0a4b78;background:#f0f0f1;color:#0a4b78}
.admin-quicktags button:disabled{border-color:#dcdcde;color:#a7aaad;cursor:default}
.admin-quicktags .is-strong{font-weight:700}.admin-quicktags .is-em{font-style:italic}.admin-quicktags .is-del{text-decoration:line-through}.admin-quicktags .is-link{text-decoration:underline}
.admin-editor-source{display:block;box-sizing:border-box;width:100%;min-height:420px;margin:1px 0 0;padding:10px;border:0;box-shadow:none;border-radius:0;outline:0;background:#fff;color:#2c3338;font-family:Consolas,Monaco,monospace;font-size:13px;line-height:150%;resize:vertical}
.admin-editor-source:focus{border:0!important;box-shadow:none!important;outline:0!important}
.tox.tox-tinymce-aux{z-index:100100}
.tox.tox-tinymce-aux .tox-dialog .tox-textarea-wrap .tox-textarea{min-height:320px;font-family:Consolas,Monaco,monospace;font-size:13px;line-height:1.5;tab-size:4;white-space:pre}
`;

/** How the text looks in the Visual tab: as WordPress's classic editor shows it. */
const CONTENT_STYLE =
    'body{margin:10px 14px;font-family:Georgia,"Times New Roman","Bitstream Charter",Times,serif;font-size:16px;line-height:1.5;color:#1d2327}' +
    'img{max-width:100%;height:auto}' +
    // A picture's sides, as WordPress's themes draw them.
    'img.alignleft{float:left;margin:.5em 1em .5em 0}img.alignright{float:right;margin:.5em 0 .5em 1em}' +
    'img.aligncenter{display:block;margin-left:auto;margin-right:auto}' +
    // What the buttons for a table, a code sample and a note write. Each theme draws these in its own way.
    'th,td{padding:.4em .6em;text-align:left;vertical-align:top}th{background:#f6f7f7}' +
    'pre{padding:.8em 1em;border:1px solid #dcdcde;background:#f6f7f7;font:13px/1.5 Consolas,Monaco,monospace;tab-size:4;overflow-x:auto}' +
    'pre code{padding:0;background:none;font:inherit}' +
    'figure.code{display:block;margin:1em 0}figure.code pre{margin:0}' +
    'figure.code figcaption{margin:0;padding:.4em 1em;border:1px solid #dcdcde;border-bottom:0;color:#50575e;font:12px/1.5 Consolas,Monaco,monospace;text-align:left}' +
    'aside.note{margin:1em 0;padding:.1em 1em;border-left:4px solid #72aee6;background:#f0f6fc}' +
    'aside.note.is-tip{border-color:#00a32a;background:#edfaef}aside.note.is-warning{border-color:#dba617;background:#fcf9e8}';

function style() {
    if (document.getElementById('admin-editor-style')) return;
    const sheet = document.createElement('style');
    sheet.id = 'admin-editor-style';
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
    if (
        /<(script|style|iframe|object|embed|form|input|button|select|textarea|svg|math|link|meta|video|audio|canvas|noscript|template)\b/i.test(
            html,
        )
    ) {
        return true;
    }
    // A code sample may say `let once = true`, which reads like a handler. Only a text that has something of the kind is
    // parsed, in a document that runs and loads nothing, to see whether an element carries one.
    return (
        /[\s"'/]on[a-z]+\s*=/i.test(html) &&
        [...new DOMParser().parseFromString(html, 'text/html').querySelectorAll('*')].some((element) =>
            element.getAttributeNames().some((name) => /^on[a-z]/.test(name)),
        )
    );
}

/** Puts the editor into `host`. */
export function mount(host: HTMLElement, options: Options): Mounted {
    style();
    const visualTab = element('button', { type: 'button', class: 'admin-editor-tab', role: 'tab' }, 'Visual');
    const textTab = element('button', { type: 'button', class: 'admin-editor-tab', role: 'tab' }, 'Text');
    const note = element(
        'p',
        { class: 'admin-editor-note', hidden: '' },
        'This text has code in it (a script, a style, an embed, a form or a handler) that the Visual editor doesn’t keep as it is. ' +
            'Change the text here and that code is removed or changed; change it in the Text tab and it stays.',
    );
    const target = element('textarea', { 'aria-hidden': 'true', tabindex: '-1' });
    const visual = element('div', { class: 'admin-editor-visual' }, note, target);
    const quicktags = element('div', { class: 'admin-quicktags', role: 'toolbar', 'aria-label': `${options.label} tags` });
    const source = element('textarea', {
        class: 'admin-editor-source',
        id: options.id,
        spellcheck: 'false',
        ...(options.describedBy ? { 'aria-describedby': options.describedBy } : {}),
    });
    const textual = element('div', { class: 'admin-editor-textual' }, quicktags, source);
    const box = element('div', { class: 'admin-editor-box' }, visual, textual);
    const tabs = element('div', { class: 'admin-editor-tabs', role: 'tablist', 'aria-label': `${options.label} editor` }, visualTab, textTab);
    const frame = element('div', { class: 'admin-editor' }, tabs, box);
    if (options.filtered) {
        frame.append(
            element(
                'p',
                { class: 'admin-editor-filtered' },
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
        textual.hidden = tab !== 'text';
        if (tab === 'visual') {
            note.hidden = !code(text);
            give();
            editor?.ui.show();
        } else {
            // Whatever of the Visual tab floats over the page, a button's tip or an open list, goes with it.
            editor?.ui.hide();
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
    const typed = () => {
        text = source.value;
        options.onChange(text);
    };
    source.addEventListener('input', typed);

    // The Text tab's buttons, as WordPress has them: each puts its tag round what is selected, or an empty
    // pair where the cursor is, with the cursor between the two.
    const put = (open: string, close: string) => {
        const { selectionStart: start, selectionEnd: end, value } = source;
        const inside = value.slice(start, end);
        source.value = value.slice(0, start) + open + inside + close + value.slice(end);
        const at = inside ? start + open.length + inside.length + close.length : start + open.length;
        source.focus();
        source.setSelectionRange(at, at);
        typed();
    };
    const tags: [string, string, () => void][] = [
        ['b', 'is-strong', () => put('<strong>', '</strong>')],
        ['i', 'is-em', () => put('<em>', '</em>')],
        [
            'link',
            'is-link',
            () => {
                const address = window.prompt('Enter the URL', 'https://');
                if (address) put(`<a href="${address.replace(/&/g, '&amp;').replace(/"/g, '&quot;')}">`, '</a>');
            },
        ],
        ['b-quote', '', () => put('\n\n<blockquote>', '</blockquote>\n\n')],
        ['del', 'is-del', () => put('<del>', '</del>')],
        ['ins', '', () => put('<ins>', '</ins>')],
        [
            'img',
            '',
            () => {
                const address = window.prompt('Enter the URL of the image', 'https://');
                if (!address) return;
                const says = window.prompt('Enter a description of the image', '') ?? '';
                const escaped = (value: string) => value.replace(/&/g, '&amp;').replace(/"/g, '&quot;');
                put(`<img src="${escaped(address)}" alt="${escaped(says)}" />`, '');
            },
        ],
        ['ul', '', () => put('<ul>\n', '</ul>\n\n')],
        ['ol', '', () => put('<ol>\n', '</ol>\n\n')],
        ['li', '', () => put('\t<li>', '</li>\n')],
        ['code', '', () => put('<code>', '</code>')],
    ];
    for (const [label, look, act] of tags) {
        const button = element('button', { type: 'button', ...(look ? { class: look } : {}) }, label);
        button.disabled = options.disabled;
        button.addEventListener('click', act);
        quicktags.append(button);
    }

    // WordPress's "Add Media", at the editor's top left: it opens the library, and what is chosen there goes
    // into the text where the cursor is, in whichever tab is open.
    if (options.media && !options.disabled) {
        const open = options.media;
        const camera = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        camera.setAttribute('viewBox', '0 0 20 20');
        camera.setAttribute('aria-hidden', 'true');
        const outline = document.createElementNS('http://www.w3.org/2000/svg', 'path');
        outline.setAttribute('d', DASHICONS['wp-media'] ?? '');
        camera.append(outline);
        const add = element('button', { type: 'button', class: 'button admin-editor-media' }, camera, 'Add Media');
        add.addEventListener('click', () => {
            void open()
                .then((chosen) => {
                    if (gone || !chosen || typeof chosen !== 'object') return;
                    const html = chosenHtml(chosen as Chosen);
                    if (!html) return;
                    if (tab === 'visual' && editor) {
                        editor.focus();
                        editor.insertContent(html);
                    } else {
                        put(html, '');
                    }
                })
                // Without the library's own file the button does nothing, and the text stays as it is.
                .catch(() => undefined);
        });
        tabs.prepend(add);
    }

    try {
        if (window.localStorage.getItem('admin.editor.wide')) frame.classList.add('is-wide');
    } catch {
        // One row, then.
    }
    host.replaceChildren(frame);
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
            // The line at the bottom, as in WordPress: where the cursor is, and how many words there are.
            statusbar: true,
            elementpath: true,
            contextmenu: false,
            height: 420,
            min_height: 240,
            resize: true,
            toolbar_mode: 'wrap',
            // On a phone it would be one row that goes on beyond the edge, and say nothing of what is there.
            mobile: { toolbar_mode: 'wrap' },
            plugins: 'link lists image wordcount',
            // WordPress's two rows. The second is shown by the last button of the first.
            toolbar: [
                'blocks bold italic bullist numlist blockquote alignleft aligncenter alignright link unlink table codesample note wpadv',
                'strikethrough hr forecolor pastetext removeformat image outdent indent undo redo',
            ],
            block_formats:
                'Paragraph=p; Heading 1=h1; Heading 2=h2; Heading 3=h3; Heading 4=h4; Heading 5=h5; Heading 6=h6; Preformatted=pre',
            formats: {
                // Underlined text as the element of that name, which the server's filter keeps.
                underline: { inline: 'u' },
                // A picture's side is a class, as WordPress writes it, and a block's the side its text is aligned to.
                // The server's filter keeps both, and nothing else of a style.
                ...Object.fromEntries(
                    (['left', 'center', 'right'] as const).map((side) => [
                        `align${side}`,
                        [
                            { selector: 'p,h1,h2,h3,h4,h5,h6,td,th,div,li', styles: { textAlign: side } },
                            { selector: 'img', collapsed: false, classes: `align${side}` },
                        ],
                    ]),
                ),
            },
            // A table is rows and cells, with one row that names the columns. How wide it is and how it is drawn is the
            // theme's, so nothing of that is written and nothing in the editor changes it.
            table_default_attributes: {},
            table_default_styles: {},
            table_default_header_rows: 1,
            table_header_type: 'sectionCells',
            table_use_colgroups: false,
            object_resizing: 'img',
            // Enter on an empty last line leaves a quote, and a note.
            end_container_on_empty_block: 'blockquote,aside',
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
                // The buttons' shapes are WordPress's own.
                for (const [name, outline] of Object.entries(DASHICONS)) {
                    made.ui.registry.addIcon(name, `<svg width="20" height="20" viewBox="0 0 20 20"><path d="${outline}"/></svg>`);
                }
                made.ui.registry.addToggleButton('wpadv', {
                    icon: 'wp-adv',
                    tooltip: 'Toolbar Toggle',
                    onAction: (api) => {
                        const wide = frame.classList.toggle('is-wide');
                        api.setActive(wide);
                        try {
                            window.localStorage.setItem('admin.editor.wide', wide ? '1' : '');
                        } catch {
                            // Where nothing can be kept, the toolbar starts as one row each time.
                        }
                    },
                    onSetup: (api) => {
                        api.setActive(frame.classList.contains('is-wide'));
                        return () => undefined;
                    },
                });
                addTables(made);
                addSamples(made);
                addNotes(made);
                // Only what the person does in the Visual tab is a change. Being handed the text is not. This listens from the
                // editor's start on and so behind everything else that does, which may still mend what was typed.
                made.on('init', () =>
                    made.on('input change undo redo ExecCommand', () => {
                        if (giving || tab !== 'visual' || !made.isDirty()) return;
                        const html = made.getContent();
                        if (html === text) return;
                        text = html;
                        given = html;
                        options.onChange(text);
                    }),
                );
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
            // The word count hears of a text only from a moment after the editor has started, so the one it
            // starts with is told to it then.
            window.setTimeout(() => gone || made.dispatch('ViewUpdate'));
        });

    return {
        invalid(invalid) {
            box.classList.toggle('is-invalid', invalid);
        },
        destroy() {
            gone = true;
            editor?.remove();
            editor = null;
            frame.remove();
        },
    };
}
