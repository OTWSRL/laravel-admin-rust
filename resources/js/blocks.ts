// What WordPress's classic editor leaves to plugins: a table, a code sample and a note, each behind a button.
//
// All three write plain HTML that a theme styles without a script. The README says to the letter what that is ("Tables,
// code samples and notes"), themes are written against it, and src/html.rs lets exactly these classes through for someone
// whose HTML is filtered. So nothing of it changes in one place alone.
import type { AstNode, Editor, Ui } from 'tinymce';

type Entries = Ui.Menu.NestedMenuItemContents[];

/** A button that opens a menu, and looks pressed while the cursor is in what it is for. */
function menuButton(editor: Editor, name: string, tooltip: string, isIn: () => boolean, entries: () => Entries) {
    editor.ui.registry.addMenuButton(name, {
        icon: name,
        tooltip,
        fetch: (show) => show(entries()),
        onSetup: (button) => {
            const look = () => button.setActive(isIn());
            editor.on('NodeChange', look);
            return () => editor.off('NodeChange', look);
        },
    });
}

/**
 * Tables. The commands are part of what the editor draws its text with. TinyMCE's own plugin adds sixty kilobytes of buttons
 * and windows to them, and its windows write widths, borders and colours as styles, which belong to a theme and which the
 * filter takes out.
 */
export function addTables(editor: Editor) {
    const cell = () => editor.dom.getParent(editor.selection.getStart(), 'td,th') as HTMLTableCellElement | null;
    const act = (text: string, icon: string, command: string, enabled = true) => ({
        type: 'menuitem' as const,
        text,
        icon,
        enabled,
        onAction: () => void editor.execCommand(command),
    });
    const line = { type: 'separator' as const };
    menuButton(
        editor,
        'table',
        'Table',
        () => cell() !== null,
        () => {
            const at = cell();
            if (!at) {
                return [
                    {
                        type: 'fancymenuitem',
                        fancytype: 'inserttable',
                        onAction: ({ numRows: rows, numColumns: columns }) => void editor.execCommand('mceInsertTable', false, { rows, columns }),
                    },
                ];
            }
            const several = editor.dom.select('td[data-mce-selected],th[data-mce-selected]').length > 1;
            const names = editor.queryCommandValue('mceTableRowType') === 'header';
            return [
                act('Insert row before', 'table-insert-row-above', 'mceTableInsertRowBefore'),
                act('Insert row after', 'table-insert-row-after', 'mceTableInsertRowAfter'),
                act('Delete row', 'table-delete-row', 'mceTableDeleteRow'),
                {
                    type: 'togglemenuitem',
                    text: 'Header row',
                    active: names,
                    onAction: () => void editor.execCommand('mceTableRowType', false, { type: names ? 'body' : 'header' }),
                },
                line,
                act('Insert column before', 'table-insert-column-before', 'mceTableInsertColBefore'),
                act('Insert column after', 'table-insert-column-after', 'mceTableInsertColAfter'),
                act('Delete column', 'table-delete-column', 'mceTableDeleteCol'),
                line,
                act('Merge cells', 'table-merge-cells', 'mceTableMergeCells', several),
                act('Split cell', 'table-split-cells', 'mceTableSplitCells', at.colSpan > 1 || at.rowSpan > 1),
                line,
                act('Delete table', 'table-delete-table', 'mceTableDelete'),
            ];
        },
    );
}

/** The languages a code sample is offered, by the names that the scripts which colour code know them by. */
const LANGUAGES: [string, string][] = [
    ['', 'Plain text'],
    ['bash', 'Bash'],
    ['c', 'C'],
    ['cpp', 'C++'],
    ['csharp', 'C#'],
    ['css', 'CSS'],
    ['diff', 'Diff'],
    ['dockerfile', 'Dockerfile'],
    ['go', 'Go'],
    ['html', 'HTML'],
    ['ini', 'INI'],
    ['java', 'Java'],
    ['javascript', 'JavaScript'],
    ['jinja', 'Jinja'],
    ['json', 'JSON'],
    ['kotlin', 'Kotlin'],
    ['markdown', 'Markdown'],
    ['nginx', 'Nginx'],
    ['php', 'PHP'],
    ['python', 'Python'],
    ['ruby', 'Ruby'],
    ['rust', 'Rust'],
    ['sh', 'Shell'],
    ['sql', 'SQL'],
    ['swift', 'Swift'],
    ['toml', 'TOML'],
    ['typescript', 'TypeScript'],
    ['xml', 'XML'],
    ['yaml', 'YAML'],
];

/** The class that names a sample's language, as src/html.rs reads it. */
const LANGUAGE = /^language-([a-z0-9][a-z0-9+#._-]{0,31})$/;

/** On an element of the Visual tab that is a code sample. It is never part of the text. */
const MARK = 'data-mce-sample';

interface Sample {
    language: string;
    file: string;
    text: string;
}

const isText = (node: AstNode) => node.type === 3;
/**
 * What is written on an element, and what stands in it, without what is noted there for the editor alone: where the cursor is,
 * and that this is a sample. One that is dragged to another place comes back with that on it.
 */
const attributes = (node: AstNode) =>
    (node.attributes ?? []).filter(({ name }) => !name.startsWith('data-mce-') && (name !== 'contenteditable' || !node.attr(MARK)));
const inside = (node: AstNode) => node.children().filter((child) => child.attr('data-mce-type') !== 'bookmark');
const isPlain = (node: AstNode) => attributes(node).length === 0;
const hasOnlyClass = (node: AstNode, named: (name: string) => boolean) => attributes(node).length === 1 && named(node.attr('class') ?? '');

/** `<pre><code class="language-rust">…</code></pre>` and nothing else in it, with or without its language. */
function isSample(pre: AstNode): boolean {
    const [code, ...more] = inside(pre);

    return (
        isPlain(pre) &&
        code?.name === 'code' &&
        more.length === 0 &&
        (isPlain(code) || hasOnlyClass(code, (name) => LANGUAGE.test(name))) &&
        inside(code).every(isText)
    );
}

/** `<figure class="code">` with the name of a file, its sample and nothing else. */
function isNamedSample(figure: AstNode): boolean {
    const [file, pre, ...more] = inside(figure).filter((child) => !isText(child) || (child.value ?? '').trim() !== '');

    return (
        hasOnlyClass(figure, (name) => name === 'code') &&
        file?.name === 'figcaption' &&
        isPlain(file) &&
        inside(file).every(isText) &&
        pre?.name === 'pre' &&
        isSample(pre) &&
        more.length === 0
    );
}

/**
 * Code samples. In the Visual tab a sample is one thing, like a picture: a line of code that is typed into a text would come
 * out with the text's own line breaks, quotes and spelling marks. It is written in a window of its own. Only what this
 * editor writes is treated so; a `pre` with anything else in it stays text, as it was.
 */
export function addSamples(editor: Editor) {
    editor.on('PreInit', () => {
        // Each is looked for from its `pre`: asked for by two names, TinyMCE begins with the one the text has first. What holds
        // one is looked at once, however many it holds.
        editor.parser.addNodeFilter('pre', (nodes) => {
            const figures = [...new Set(nodes.map(({ parent }) => parent))].filter((around) => around?.name === 'figure' && isNamedSample(around));
            const named = new Set(figures);
            for (const pre of nodes) {
                const sample = named.has(pre.parent) ? pre.parent : isSample(pre) ? pre : null;
                sample?.attr({ contenteditable: 'false', [MARK]: '1' });
            }
        });
        editor.serializer.addAttributeFilter(MARK, (nodes) => {
            for (const node of nodes) node.attr({ contenteditable: null, [MARK]: null });
        });
    });

    const chosen = () => {
        const node = editor.selection.getNode() as HTMLElement;
        return node.hasAttribute(MARK) ? node : null;
    };
    const html = ({ language, file, text }: Sample) => {
        const { dom } = editor;
        const code = dom.createHTML('code', language ? { class: `language-${language}` } : {}, dom.encode(text));
        const pre = dom.createHTML('pre', {}, code);

        return file ? dom.createHTML('figure', { class: 'code' }, dom.createHTML('figcaption', {}, dom.encode(file)) + pre) : pre;
    };
    /** What stands in an element, a line to each of its lines. */
    const lines = (element: HTMLElement) => {
        const copy = element.cloneNode(true) as HTMLElement;
        for (const end of copy.querySelectorAll('br')) end.replaceWith('\n');

        return copy.textContent ?? '';
    };
    /** What is selected. Code that came in as paragraphs has a line to each, and not an empty one between them. */
    const selected = () => {
        const text = editor.selection.getContent({ format: 'text' });

        return editor.selection.getSelectedBlocks().length > 1 ? text.replaceAll('\n\n', '\n') : text;
    };
    /** The sample that ends the text, if one does. */
    const atTheEnd = () => {
        let last = editor.getBody().lastElementChild as HTMLElement | null;
        // Behind the text the editor keeps what it draws a cursor and a chosen element with.
        while (last?.matches('[data-mce-bogus],[data-mce-caret]')) last = last.previousElementSibling as HTMLElement | null;

        return last?.hasAttribute(MARK) ? last : null;
    };
    const goBehind = (sample: HTMLElement) => {
        editor.selection.select(sample);
        editor.selection.collapse(false);
    };
    /** Gives a sample another text, language or file. One without a text is none. */
    const change = (there: HTMLElement, sample: Sample) => {
        editor.selection.select(there);
        if (sample.text) editor.insertContent(html(sample));
        else editor.execCommand('Delete');
    };
    /** Puts a new one where the cursor is, in the place of the preformatted text it is made of, or of what is selected. */
    const put = (preformatted: HTMLElement | null, sample: Sample) => {
        if (!sample.text) return;
        if (preformatted) {
            const line = editor.dom.create('p', {}, '<br data-mce-bogus="1">');
            editor.dom.replace(line, preformatted);
            editor.selection.setCursorLocation(line, 0);
        } else if (!editor.selection.isCollapsed()) {
            editor.execCommand('Delete');
        }
        editor.insertContent(html(sample));
        // It is written on behind it.
        editor.selection.collapse(false);
    };

    // The next sample starts with the language of the last: a text is rarely about many.
    let last = '';
    const open = () => {
        const sample = chosen();
        // With the cursor in preformatted text, that text is what becomes a sample.
        const preformatted =
            !sample && editor.selection.isCollapsed() ? (editor.dom.getParent(editor.selection.getStart(), 'pre') as HTMLElement | null) : null;
        const code = sample?.querySelector('code') ?? preformatted;
        const now: Sample = {
            language: sample ? (LANGUAGE.exec(code?.className ?? '')?.[1] ?? '') : last,
            file: sample?.querySelector('figcaption')?.textContent ?? '',
            text: code ? lines(code) : selected(),
        };
        const known = LANGUAGES.some(([language]) => language === now.language);
        const languages = known ? LANGUAGES : [...LANGUAGES, [now.language, now.language] as [string, string]];
        editor.windowManager.open<Sample & Ui.Dialog.DialogData>({
            title: 'Code sample',
            size: 'medium',
            body: {
                type: 'panel',
                items: [
                    {
                        type: 'grid',
                        columns: 2,
                        items: [
                            {
                                type: 'selectbox',
                                name: 'language',
                                label: 'Language',
                                items: languages.map(([value, text]) => ({ value, text })),
                            },
                            { type: 'input', name: 'file', label: 'File name (optional)' },
                        ],
                    },
                    { type: 'textarea', name: 'text', label: 'Code', spellcheck: false },
                ],
            },
            buttons: [
                { type: 'cancel', name: 'cancel', text: 'Cancel' },
                { type: 'submit', name: 'save', text: 'Save', buttonType: 'primary' },
            ],
            initialData: { ...now },
            onSubmit: (dialog) => {
                const { language, file, text } = dialog.getData();
                dialog.close();
                last = language;
                // A sample that is saved as it was stays as it was, to the last line end.
                if (sample && language === now.language && file === now.file && text === now.text) return;
                const written = { language, file: file.trim(), text: text.trimEnd() };
                editor.undoManager.transact(() => (sample ? change(sample, written) : put(preformatted, written)));
            },
        });
    };

    editor.ui.registry.addToggleButton('codesample', {
        icon: 'codesample',
        tooltip: 'Insert/edit code sample',
        onAction: open,
        onSetup: (button) => {
            const look = () => button.setActive(chosen() !== null);
            editor.on('NodeChange', look);
            return () => editor.off('NodeChange', look);
        },
    });
    editor.on('dblclick', () => {
        if (chosen() && !editor.mode.isReadOnly()) open();
    });
    // Nothing is typed into a sample that is chosen. Enter goes on below it, in a paragraph of its own; and below the
    // sample that ends a text there is no other line for the arrow or the mouse to go to.
    editor.on('keydown', (event) => {
        const sample = editor.mode.isReadOnly() ? null : chosen();
        if (sample && event.key === 'Enter') {
            event.preventDefault();
            editor.undoManager.transact(() => {
                const paragraph = editor.dom.create('p', {}, '<br data-mce-bogus="1">');
                editor.dom.insertAfter(paragraph, sample);
                editor.selection.setCursorLocation(paragraph, 0);
            });
        } else if (sample && event.key === 'ArrowDown' && sample === atTheEnd()) {
            event.preventDefault();
            goBehind(sample);
        }
    });
    editor.on('click', (event) => {
        const last = atTheEnd();
        if (last && event.clientY > last.getBoundingClientRect().bottom) goBehind(last);
    });
    // While somebody types, TinyMCE makes the spaces that a browser would not draw no-break ones, and turns them back when
    // they are drawn again. Beside a sample it takes two more for such: the one behind a paragraph's first word and the one
    // before its last, where that word is bold, a link or code. They are turned back here, after TinyMCE has looked at them.
    editor.on('init', () =>
        editor.on('input', (event) => {
            const { startContainer, startOffset } = editor.selection.getRng();
            if (event.isComposing || startContainer.nodeType !== 3) return;
            const text = startContainer as Text;
            let typed = text.data;
            if (/^\u00a0\S/.test(typed) && /\S$/.test(text.previousSibling?.textContent ?? '')) typed = ` ${typed.slice(1)}`;
            if (/\S\u00a0$/.test(typed) && /^\S/.test(text.nextSibling?.textContent ?? '')) typed = `${typed.slice(0, -1)} `;
            if (typed === text.data) return;
            text.data = typed;
            editor.selection.setCursorLocation(text, startOffset);
        }),
    );
}

/** The kinds of a note: what it is called, which is the word it begins with, and its class beside `note`. */
const NOTES: [string, string][] = [
    ['Note', ''],
    ['Tip', 'is-tip'],
    ['Warning', 'is-warning'],
];

/** The word a note begins with, and the space behind it. */
const WORD = new RegExp(`^\\s*(?:${NOTES.map(([word]) => word).join('|')}):\\s*`);

/**
 * Notes. One is a block round others, like a quote, and its first paragraph begins with the word for what it is. The word is
 * part of the text, so it is there in a feed, in a search's answer and for whoever hears the page.
 */
export function addNotes(editor: Editor) {
    editor.on('PreInit', () => editor.formatter.register('note', { block: 'aside', classes: ['note'], wrapper: true, remove: 'all' }));

    const at = () => editor.dom.getParent(editor.selection.getStart(), 'aside.note') as HTMLElement | null;

    /** Whether the editor notes in this element where the cursor is, while the text around it changes. */
    const isPlace = (node: Node) => (node as HTMLElement).dataset?.mceType === 'bookmark';
    const textsOf = (element: Node) => {
        const walk = editor.getDoc().createTreeWalker(element, NodeFilter.SHOW_TEXT);
        const texts: Text[] = [];
        while (walk.nextNode()) if (!isPlace(walk.currentNode.parentNode!)) texts.push(walk.currentNode as Text);

        return texts;
    };
    const isBlank = (paragraph: HTMLElement) => {
        const copy = paragraph.cloneNode(true) as HTMLElement;
        for (const element of copy.querySelectorAll('span')) if (isPlace(element)) element.remove();

        return editor.dom.isEmpty(copy);
    };
    /** The paragraph a note begins with, if it begins with one. */
    const opening = (note: HTMLElement) => {
        const first = [...note.childNodes].find((node) => !isPlace(node) && (node as Text).data?.trim() !== '');

        return first?.nodeName === 'P' ? (first as HTMLElement) : null;
    };

    /** Takes the word off a paragraph that begins with one, and with it what held nothing else. */
    const takeWord = (paragraph: HTMLElement) => {
        const texts = textsOf(paragraph);
        let left = WORD.exec(texts.map(({ data }) => data).join(''))?.[0].length ?? 0;
        for (const text of texts) {
            if (!left) return;
            const taken = Math.min(left, text.length);
            text.deleteData(0, taken);
            left -= taken;
            if (text.length) return;
            let holder = text.parentElement!;
            text.remove();
            while (holder !== paragraph && !textsOf(holder).length) {
                const around = holder.parentElement!;
                editor.dom.remove(holder, true);
                holder = around;
            }
        }
    };

    /** Puts the word in front of the note's first paragraph, which is made where there is none. */
    const putWord = (note: HTMLElement, word: string) => {
        const { dom, selection } = editor;
        // Where the cursor is stays noted in the text while nodes come and go in front of it.
        const place = selection.getBookmark();
        let first = opening(note);
        if (!first) {
            first = dom.create('p');
            note.prepend(first);
            // In a cell a text needs no paragraph, so it is right in the note then.
            while (first.nextSibling && !dom.isBlock(first.nextSibling)) first.append(first.nextSibling);
        }
        takeWord(first);
        const head = dom.create('strong', {}, `${word}:`);
        const isEmpty = isBlank(first);
        if (!isEmpty) first.prepend(head, ' ');
        selection.moveToBookmark(place);
        if (!isEmpty) return;
        // An empty note is written next, behind its word. A plain space would not be drawn while nothing stands behind it.
        const space = editor.getDoc().createTextNode('\u00a0');
        first.replaceChildren(head, space);
        selection.setCursorLocation(space, 1);
    };

    const make = (word: string, kind: string) =>
        editor.undoManager.transact(() => {
            if (!at()) editor.formatter.apply('note');
            const note = at();
            if (!note) return;
            for (const [, other] of NOTES) if (other) note.classList.remove(other);
            if (kind) note.classList.add(kind);
            putWord(note, word);
            editor.nodeChanged();
            editor.focus();
        });

    const remove = (note: HTMLElement) =>
        editor.undoManager.transact(() => {
            const place = editor.selection.getBookmark();
            const first = opening(note);
            if (first) takeWord(first);
            editor.dom.remove(note, true);
            editor.selection.moveToBookmark(place);
            editor.nodeChanged();
            editor.focus();
        });

    menuButton(
        editor,
        'note',
        'Note',
        () => at() !== null,
        () => {
            const note = at();
            const is = note && (NOTES.find(([, kind]) => kind && note.classList.contains(kind))?.[1] ?? '');
            const kinds = NOTES.map(([word, kind]) => ({
                type: 'togglemenuitem' as const,
                text: word,
                active: is === kind,
                onAction: () => make(word, kind),
            }));

            return note ? [...kinds, { type: 'separator' }, { type: 'menuitem', text: 'Remove note', onAction: () => remove(note) }] : kinds;
        },
    );
}
