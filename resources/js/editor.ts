// The editor for formatted text: WordPress's classic editor in looks and in what it writes, on TipTap.
//
// This file is built on its own, as dist/editor.js, and a page fetches it only when its form has a field of
// formatted text. It has no part of the admin's script in it and the admin's script has no part of it: the
// page hands it an element and a value, and is told the HTML whenever it changes.
//
// What it writes is cleaned again by the server when it is saved. Nothing here is what keeps a page safe.
import { Editor } from '@tiptap/core';
import TextAlign from '@tiptap/extension-text-align';
import StarterKit from '@tiptap/starter-kit';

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
    /** Told the HTML after every change. Empty text is the empty string. */
    onChange(html: string): void;
}

export interface Mounted {
    /** Marks the field as having a problem, or not. */
    invalid(invalid: boolean): void;
    /** Puts the cursor at the end of the text, for someone who was already writing. */
    focus(): void;
    destroy(): void;
}

const STYLE = `
.otw-editor{max-width:900px}
.otw-editor-tabs{display:flex;justify-content:flex-end;gap:4px}
.otw-editor-tab{margin:0;padding:3px 10px 4px;border:1px solid #dcdcde;border-bottom:0;background:#f0f0f1;color:#646970;font-size:13px;line-height:1.46;cursor:pointer}
.otw-editor-tab[aria-selected=true]{background:#f6f7f7;color:#50575e;border-bottom:1px solid #f6f7f7;margin-bottom:-1px}
.otw-editor-box{border:1px solid #dcdcde;background:#fff}
.otw-editor-box.is-invalid{border-color:#d63638}
.otw-editor-toolbar{display:flex;flex-wrap:wrap;align-items:center;gap:2px;padding:3px;border-bottom:1px solid #dcdcde;background:#f6f7f7}
.otw-editor-toolbar select{min-height:28px;height:28px;margin:0 4px 0 0;padding:0 24px 0 8px;font-size:13px;line-height:2}
.otw-editor-toolbar button{display:inline-flex;align-items:center;justify-content:center;width:30px;height:28px;margin:0;padding:0;border:1px solid transparent;border-radius:2px;background:none;color:#50575e;cursor:pointer}
.otw-editor-toolbar button:hover:not(:disabled){border-color:#8c8f94;background:#f0f0f1;color:#1d2327}
.otw-editor-toolbar button[aria-pressed=true]{border-color:#50575e;background:#dcdcde;color:#1d2327}
.otw-editor-toolbar button:disabled{opacity:.45;cursor:default}
.otw-editor-toolbar svg{width:20px;height:20px;fill:none;stroke:currentColor;stroke-width:2;stroke-linecap:round;stroke-linejoin:round}
.otw-editor-toolbar .otw-letter{font:700 15px/1 Georgia,"Times New Roman",serif}
.otw-editor-sep{width:1px;height:20px;margin:0 3px;background:#dcdcde}
.otw-editor-link{display:flex;align-items:center;gap:6px;padding:6px;border-bottom:1px solid #dcdcde;background:#fff}
.otw-editor-link input{flex:1;min-width:0}
.otw-editor-content .ProseMirror{min-height:300px;max-height:70vh;overflow:auto;padding:10px 14px;outline:0;font-family:Georgia,"Times New Roman","Bitstream Charter",Times,serif;font-size:16px;line-height:1.5;color:#1d2327;white-space:pre-wrap;word-wrap:break-word}
.otw-editor-content .ProseMirror:focus-visible{box-shadow:inset 0 0 0 1px var(--wp-highlight,#2271b1)}
.otw-editor-content .ProseMirror>*:first-child{margin-top:0}
.otw-editor-content .ProseMirror p{margin:0 0 1em;font-size:16px;line-height:1.5}
.otw-editor-content .ProseMirror h1,.otw-editor-content .ProseMirror h2,.otw-editor-content .ProseMirror h3,.otw-editor-content .ProseMirror h4,.otw-editor-content .ProseMirror h5,.otw-editor-content .ProseMirror h6{margin:1em 0 .5em;padding:0;font-family:inherit;font-weight:700;line-height:1.3;color:inherit}
.otw-editor-content .ProseMirror h1{font-size:2em}.otw-editor-content .ProseMirror h2{font-size:1.5em}.otw-editor-content .ProseMirror h3{font-size:1.17em}.otw-editor-content .ProseMirror h4{font-size:1em}.otw-editor-content .ProseMirror h5{font-size:.83em}.otw-editor-content .ProseMirror h6{font-size:.67em}
.otw-editor-content .ProseMirror ul{list-style:disc;margin:0 0 1em 1.5em;padding:0}
.otw-editor-content .ProseMirror ol{list-style:decimal;margin:0 0 1em 1.5em;padding:0}
.otw-editor-content .ProseMirror li{margin:0}.otw-editor-content .ProseMirror li p{margin:0}
.otw-editor-content .ProseMirror blockquote{margin:0 0 1em;padding-left:1em;border-left:4px solid #dcdcde;color:#50575e}
.otw-editor-content .ProseMirror pre{margin:0 0 1em;padding:10px;background:#f6f7f7;font:13px/1.5 Consolas,Monaco,monospace;white-space:pre-wrap}
.otw-editor-content .ProseMirror code{background:#f0f0f1;font:13px/1.5 Consolas,Monaco,monospace}
.otw-editor-content .ProseMirror pre code{background:none}
.otw-editor-content .ProseMirror hr{margin:1em 0;border:0;border-top:1px solid #8c8f94}
.otw-editor-content .ProseMirror a{color:var(--wp-highlight,#2271b1);text-decoration:underline;cursor:text}
.otw-editor-source{display:block;width:100%;min-height:320px;margin:0;padding:10px;border:0;box-shadow:none;border-radius:0;font:13px/1.5 Consolas,Monaco,monospace;resize:vertical}
.otw-editor [hidden]{display:none!important}
`;

function style() {
    if (document.getElementById('otw-editor-style')) return;
    const sheet = document.createElement('style');
    sheet.id = 'otw-editor-style';
    sheet.textContent = STYLE;
    document.head.append(sheet);
}

/** An element with its attributes and children. Text is set as text, never as markup. */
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

/** A toolbar picture, drawn from the lines given. These texts are this file's own, never anything that was typed. */
function icon(lines: string): SVGElement {
    const holder = document.createElement('span');
    holder.innerHTML = `<svg viewBox="0 0 20 20" aria-hidden="true" focusable="false">${lines}</svg>`;

    return holder.firstElementChild as SVGElement;
}

function letter(text: string, style = ''): HTMLElement {
    return element('span', { class: 'otw-letter', style, 'aria-hidden': 'true' }, text);
}

const ICONS = {
    bullets: '<path d="M8 5h9M8 10h9M8 15h9"/><circle cx="3.5" cy="5" r=".8"/><circle cx="3.5" cy="10" r=".8"/><circle cx="3.5" cy="15" r=".8"/>',
    numbers: '<path d="M8 5h9M8 10h9M8 15h9M3 3.5l1-.5v4M2.7 12.3c.3-.9 2-.9 2 .2 0 .8-2 1.6-2 2.7h2.1"/>',
    quote: '<path d="M4 13V9.5C4 7.5 5 6 7 6M11 13V9.5c0-2 1-3.5 3-3.5M4 10h3v3H4zM11 10h3v3h-3z"/>',
    left: '<path d="M3 5h14M3 8.5h9M3 12h14M3 15.5h9"/>',
    center: '<path d="M3 5h14M5.5 8.5h9M3 12h14M5.5 15.5h9"/>',
    right: '<path d="M3 5h14M8 8.5h9M3 12h14M8 15.5h9"/>',
    link: '<path d="M8.5 11.5a3 3 0 004.2 0l2.6-2.6a3 3 0 00-4.2-4.2l-.9.9M11.5 8.5a3 3 0 00-4.2 0l-2.6 2.6a3 3 0 004.2 4.2l.9-.9"/>',
    unlink: '<path d="M11.2 5.6l.9-.9a3 3 0 014.2 4.2l-.9.9M8.8 14.4l-.9.9a3 3 0 01-4.2-4.2l.9-.9M3 3l14 14"/>',
    rule: '<path d="M3 10h14"/>',
    undo: '<path d="M7 4L3 8l4 4M3 8h8a5 5 0 010 10H8"/>',
    redo: '<path d="M13 4l4 4-4 4M17 8H9a5 5 0 000 10h3"/>',
    clear: '<path d="M5 4h11M10.5 4L8 16M4 16h8M13 12l4 4M17 12l-4 4"/>',
};

/** What a link may lead to: the web, mail, a telephone, or a place on this site. The server holds the same rule. */
function linkable(address: string): boolean {
    return /^(https?:\/\/|mailto:|tel:|\/|#|\?)/i.test(address) && !/[\u0000-\u0020]/.test(address);
}

const BLOCKS: [string, string][] = [
    ['p', 'Paragraph'],
    ['1', 'Heading 1'],
    ['2', 'Heading 2'],
    ['3', 'Heading 3'],
    ['4', 'Heading 4'],
    ['5', 'Heading 5'],
    ['6', 'Heading 6'],
    ['pre', 'Preformatted'],
];

/** Puts the editor into `host`. */
export function mount(host: HTMLElement, options: Options): Mounted {
    style();
    const visualTab = element('button', { type: 'button', class: 'otw-editor-tab', role: 'tab', 'aria-selected': 'true' }, 'Visual');
    const textTab = element('button', { type: 'button', class: 'otw-editor-tab', role: 'tab', 'aria-selected': 'false' }, 'Text');
    const toolbar = element('div', { class: 'otw-editor-toolbar', role: 'toolbar', 'aria-label': `${options.label} formatting` });
    const linkBar = element('div', { class: 'otw-editor-link', hidden: '' });
    const content = element('div', { class: 'otw-editor-content' });
    const source = element('textarea', {
        class: 'otw-editor-source',
        id: options.id,
        spellcheck: 'false',
        hidden: '',
        ...(options.describedBy ? { 'aria-describedby': options.describedBy } : {}),
    });
    const box = element('div', { class: 'otw-editor-box' }, toolbar, linkBar, content, source);
    const wrap = element(
        'div',
        { class: 'otw-editor' },
        element('div', { class: 'otw-editor-tabs', role: 'tablist', 'aria-label': `${options.label} editor` }, visualTab, textTab),
        box,
    );
    source.value = options.value;
    source.disabled = options.disabled;

    const editor = new Editor({
        element: content,
        content: options.value,
        editable: !options.disabled,
        // The page's policy allows no style the server didn't send, and the styles are above.
        injectCSS: false,
        extensions: [
            StarterKit.configure({
                // A link in the editor is text to edit, not somewhere to go.
                link: { openOnClick: false, autolink: true, HTMLAttributes: { rel: 'noopener noreferrer', target: null } },
            }),
            TextAlign.configure({ types: ['heading', 'paragraph'], alignments: ['left', 'center', 'right'] }),
        ],
        editorProps: {
            attributes: {
                id: `${options.id}-visual`,
                role: 'textbox',
                'aria-multiline': 'true',
                'aria-label': options.label,
                ...(options.describedBy ? { 'aria-describedby': options.describedBy } : {}),
            },
        },
        onUpdate: () => options.onChange(written()),
        onSelectionUpdate: () => refresh(),
        onTransaction: () => refresh(),
    });

    /**
     * The text as HTML, and nothing for no text. The editor keeps an empty paragraph after a list or a line, as
     * somewhere to go on writing; it is no part of what was written.
     */
    function written(): string {
        return editor.isEmpty ? '' : editor.getHTML().replace(/(<p><\/p>)+$/, '');
    }

    type Check = () => boolean;
    const buttons: { button: HTMLButtonElement; active?: Check; able?: Check }[] = [];
    const button = (label: string, picture: Node, run: () => void, active?: Check, able?: Check) => {
        const made = element('button', { type: 'button', title: label, 'aria-label': label }, picture);
        if (active) made.setAttribute('aria-pressed', 'false');
        made.disabled = options.disabled;
        // The click must not take the selection away from the text it is about.
        made.addEventListener('mousedown', (event) => event.preventDefault());
        made.addEventListener('click', run);
        buttons.push({ button: made, active, able });

        return made;
    };
    const chain = () => editor.chain().focus();
    /** An alignment is put on, or taken off again when it is the one already there. */
    const align = (side: 'left' | 'center' | 'right') => () =>
        editor.isActive({ textAlign: side }) ? chain().unsetTextAlign().run() : chain().setTextAlign(side).run();

    const blocks = element('select', { 'aria-label': 'Paragraph format' });
    for (const [value, label] of BLOCKS) blocks.append(element('option', { value }, label));
    blocks.disabled = options.disabled;
    blocks.addEventListener('change', () => {
        const chosen = blocks.value;
        if (chosen === 'p') chain().setParagraph().run();
        else if (chosen === 'pre') chain().setCodeBlock().run();
        else chain().setHeading({ level: Number(chosen) as 1 | 2 | 3 | 4 | 5 | 6 }).run();
    });

    const linkInput = element('input', { type: 'url', class: 'regular-text', 'aria-label': 'Link address', placeholder: 'https://' });
    const closeLink = () => {
        linkBar.hidden = true;
        editor.commands.focus();
    };
    const applyLink = () => {
        const address = linkInput.value.trim();
        if (address === '') chain().extendMarkRange('link').unsetLink().run();
        else if (linkable(address)) chain().extendMarkRange('link').setLink({ href: address }).run();
        else {
            linkInput.setAttribute('aria-invalid', 'true');
            return;
        }
        closeLink();
    };
    linkInput.addEventListener('keydown', (event) => {
        // Enter belongs to the link here, not to the form the editor sits in.
        if (event.key === 'Enter') {
            event.preventDefault();
            applyLink();
        } else if (event.key === 'Escape') {
            event.preventDefault();
            closeLink();
        }
    });
    const applyButton = element('button', { type: 'button', class: 'button button-primary' }, 'Apply');
    applyButton.addEventListener('click', applyLink);
    const cancelButton = element('button', { type: 'button', class: 'button' }, 'Cancel');
    cancelButton.addEventListener('click', closeLink);
    linkBar.append(linkInput, applyButton, cancelButton);
    const openLink = () => {
        linkInput.value = String(editor.getAttributes('link').href ?? '');
        linkInput.removeAttribute('aria-invalid');
        linkBar.hidden = false;
        linkInput.focus();
        linkInput.select();
    };

    const separator = () => element('span', { class: 'otw-editor-sep', 'aria-hidden': 'true' });
    toolbar.append(
        blocks,
        button('Bold', letter('B'), () => chain().toggleBold().run(), () => editor.isActive('bold')),
        button('Italic', letter('I', 'font-style:italic'), () => chain().toggleItalic().run(), () => editor.isActive('italic')),
        button('Underline', letter('U', 'text-decoration:underline'), () => chain().toggleUnderline().run(), () => editor.isActive('underline')),
        button('Strikethrough', letter('S', 'text-decoration:line-through'), () => chain().toggleStrike().run(), () => editor.isActive('strike')),
        separator(),
        button('Bulleted list', icon(ICONS.bullets), () => chain().toggleBulletList().run(), () => editor.isActive('bulletList')),
        button('Numbered list', icon(ICONS.numbers), () => chain().toggleOrderedList().run(), () => editor.isActive('orderedList')),
        button('Blockquote', icon(ICONS.quote), () => chain().toggleBlockquote().run(), () => editor.isActive('blockquote')),
        separator(),
        button('Align left', icon(ICONS.left), align('left'), () => editor.isActive({ textAlign: 'left' })),
        button('Align center', icon(ICONS.center), align('center'), () => editor.isActive({ textAlign: 'center' })),
        button('Align right', icon(ICONS.right), align('right'), () => editor.isActive({ textAlign: 'right' })),
        separator(),
        button('Insert or edit link', icon(ICONS.link), openLink, () => editor.isActive('link')),
        button('Remove link', icon(ICONS.unlink), () => chain().extendMarkRange('link').unsetLink().run(), undefined, () => editor.isActive('link')),
        button('Horizontal line', icon(ICONS.rule), () => chain().setHorizontalRule().run()),
        separator(),
        button('Clear formatting', icon(ICONS.clear), () => chain().unsetAllMarks().clearNodes().run()),
        button('Undo', icon(ICONS.undo), () => chain().undo().run(), undefined, () => editor.can().undo()),
        button('Redo', icon(ICONS.redo), () => chain().redo().run(), undefined, () => editor.can().redo()),
    );

    /** Shows on the toolbar what the text under the cursor is. */
    function refresh() {
        if (editor.isDestroyed) return;
        for (const { button, active, able } of buttons) {
            if (active) button.setAttribute('aria-pressed', String(active()));
            if (able) button.disabled = options.disabled || !able();
        }
        const heading = editor.getAttributes('heading').level as number | undefined;
        blocks.value = editor.isActive('heading') && heading ? String(heading) : editor.isActive('codeBlock') ? 'pre' : 'p';
    }

    /** The Visual tab shows the text as it will read; the Text tab shows its HTML. One is shown at a time. */
    const show = (visual: boolean) => {
        if (visual) {
            // What was typed as HTML becomes the text, kept to what the editor can hold.
            editor.commands.setContent(source.value, { emitUpdate: false });
            options.onChange(written());
        } else {
            source.value = written();
        }
        toolbar.hidden = !visual;
        content.hidden = !visual;
        linkBar.hidden = true;
        source.hidden = visual;
        visualTab.setAttribute('aria-selected', String(visual));
        textTab.setAttribute('aria-selected', String(!visual));
    };
    visualTab.addEventListener('click', () => visualTab.getAttribute('aria-selected') !== 'true' && show(true));
    textTab.addEventListener('click', () => textTab.getAttribute('aria-selected') !== 'true' && show(false));
    source.addEventListener('input', () => options.onChange(source.value.trim()));

    const invalid = (problem: boolean) => {
        box.classList.toggle('is-invalid', problem);
        for (const field of [editor.view.dom, source]) {
            if (problem) field.setAttribute('aria-invalid', 'true');
            else field.removeAttribute('aria-invalid');
        }
    };
    invalid(options.invalid);
    host.replaceChildren(wrap);
    refresh();

    return {
        invalid,
        focus: () => void editor.commands.focus('end'),
        destroy() {
            editor.destroy();
            wrap.remove();
        },
    };
}
