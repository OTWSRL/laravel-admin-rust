// The building blocks for files: a list shown as a grid of tiles, the screen that takes uploads, a form's attachment
// field, and the chooser that the editor's "Add Media" button and an attachment field open.
//
// This file is built on its own, as dist/media.js, and a page fetches it only when it shows one of the four. It has
// no part of the admin's script in it and the admin's script has no part of it: the page hands it an element and
// what to show, as it hands the editor one.
//
// Nothing here is what keeps a site safe. Who may see the library, who may add to it and which files are taken
// are the server's to judge, at the addresses this file asks. What it draws, it draws as text and as elements it
// makes itself: no text from a record is ever read as HTML.

export interface Size {
    name: string;
    label: string;
    url: string;
    width: number;
    height: number;
}

/** A file a record stands for, as the server sends it. */
export interface Attachment {
    url: string;
    name: string;
    title: string;
    mime: string;
    alt: string;
    picture: boolean;
    width: number | null;
    height: number | null;
    sizes: Size[];
}

export interface Row {
    id: string;
    cells: Record<string, string>;
    locked?: boolean;
    file?: Attachment;
}

/** What a resource's upload screen takes. */
export interface Uploads {
    max_bytes: number;
    accept: string[];
}

export interface Mounted {
    destroy(): void;
}

/** What the chooser hands back: the record, and how its picture is to be shown. */
export interface Picked {
    id: string;
    file: Attachment;
    /** The address, width and height of the size chosen. The file itself is the full size. */
    size: { name: string; url: string; width: number | null; height: number | null };
    align: 'none' | 'left' | 'center' | 'right';
    alt: string;
}

const STYLE = `
.admin-grid{display:flex;flex-wrap:wrap;gap:12px;margin:12px 0;padding:0;list-style:none}
.admin-tile{position:relative;box-sizing:border-box;width:150px;height:150px;margin:0;background:#f0f0f1;box-shadow:inset 0 0 15px rgba(0,0,0,.1),inset 0 0 0 1px rgba(0,0,0,.05)}
.admin-tile>a,.admin-tile>button,.admin-tile>span{display:flex;flex-direction:column;align-items:center;justify-content:center;box-sizing:border-box;width:100%;height:100%;margin:0;padding:0;border:0;background:none;color:#2c3338;text-decoration:none;cursor:pointer;overflow:hidden;font:inherit}
.admin-tile>span{cursor:default}
.admin-tile img{width:100%;height:100%;object-fit:cover}
.admin-tile .admin-file{display:flex;flex-direction:column;align-items:center;gap:6px;padding:8px;font-size:12px;line-height:1.3;text-align:center;word-break:break-word}
.admin-tile .admin-file svg{width:48px;height:60px;fill:#8c8f94}
.admin-tile>a:focus,.admin-tile>button:focus{outline:0;box-shadow:inset 0 0 0 3px #fff,inset 0 0 0 7px var(--wp-highlight,#3858e9)}
.admin-tile>button[aria-pressed=true]{box-shadow:inset 0 0 0 3px #fff,inset 0 0 0 7px var(--wp-highlight,#3858e9)}
.admin-tile input[type=checkbox]{position:absolute;top:6px;left:6px;margin:0;z-index:1}
.admin-grid-empty{margin:12px 0;padding:24px;background:#fff;border:1px solid #c3c4c7;color:#646970}

.admin-upload{margin:16px 0}
.admin-drop{box-sizing:border-box;padding:48px 16px;border:4px dashed #c3c4c7;background:#fff;text-align:center;color:#3c434a}
.admin-drop.is-over{border-color:var(--wp-highlight,#3858e9);background:#f6f7f7}
.admin-drop h2{margin:0 0 4px;font-size:20px;font-weight:400;line-height:1.4}
.admin-drop p{margin:6px 0}
.admin-drop .button{min-height:46px;padding:0 36px;font-size:14px;line-height:3.14285714}
.admin-upload-max{color:#646970}
.admin-uploads{margin:16px 0 0;padding:0;list-style:none}
.admin-uploads li{display:flex;align-items:center;gap:12px;min-height:48px;margin:0 0 8px;padding:8px 12px;border:1px solid #c3c4c7;background:#fff;box-shadow:0 1px 1px rgba(0,0,0,.04)}
.admin-uploads img,.admin-uploads .admin-thumb{flex:none;width:48px;height:48px;object-fit:cover;background:#f0f0f1}
.admin-uploads .admin-name{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:600}
.admin-uploads .admin-said{flex:none;color:#646970}
.admin-uploads .is-error{border-left:4px solid #d63638}
.admin-uploads .is-error .admin-said{flex:2;color:#d63638;white-space:normal}
.admin-uploads progress{flex:none;width:140px;height:12px}

.admin-attachment{display:flex;flex-wrap:wrap;align-items:flex-start;gap:12px}
.admin-attachment img{display:block;max-width:100%;height:auto;max-height:420px;background:#f0f0f1}
.admin-attachment .admin-file{display:flex;align-items:center;gap:8px}
.admin-attachment .admin-file svg{width:32px;height:40px;fill:#8c8f94}
.admin-attachment-buttons{display:flex;gap:8px;flex-basis:100%}

.admin-picker-back{position:fixed;inset:0;z-index:159900;background:rgba(0,0,0,.7)}
.admin-picker{position:fixed;inset:30px;z-index:160000;display:flex;flex-direction:column;background:#fff;box-shadow:0 5px 15px rgba(0,0,0,.7);font-size:13px;color:#3c434a}
.admin-picker-head{display:flex;align-items:center;justify-content:space-between;padding:0 16px;height:50px;border-bottom:1px solid #dcdcde}
.admin-picker-head h1{margin:0;padding:0;font-size:22px;font-weight:600;line-height:50px}
.admin-picker-close{width:50px;height:50px;margin-right:-16px;border:0;border-left:1px solid #dcdcde;background:none;color:#646970;font-size:24px;line-height:1;cursor:pointer}
.admin-picker-close:hover,.admin-picker-close:focus{color:#135e96}
.admin-picker-tabs{display:flex;gap:0;padding:0 16px;border-bottom:1px solid #dcdcde}
.admin-picker-tabs button{margin:0 0 -1px;padding:8px 12px;border:1px solid transparent;border-bottom:0;background:none;color:#2271b1;font-size:14px;cursor:pointer}
.admin-picker-tabs button[aria-selected=true]{border-color:#dcdcde;background:#fff;color:#1d2327}
.admin-picker-body{flex:1;display:flex;min-height:0}
.admin-picker-main{flex:1;min-width:0;overflow:auto;padding:0 16px 16px}
.admin-picker-tools{display:flex;flex-wrap:wrap;align-items:center;gap:8px;padding:12px 0 0}
.admin-picker-tools input[type=search]{margin-left:auto;min-width:200px}
.admin-picker-side{flex:none;box-sizing:border-box;width:280px;overflow:auto;padding:12px 16px;border-left:1px solid #dcdcde;background:#f6f7f7}
.admin-picker-side h2{margin:0 0 8px;font-size:12px;font-weight:600;text-transform:uppercase;color:#646970}
.admin-picker-side img{display:block;max-width:100%;max-height:160px;margin:0 0 8px}
.admin-picker-side label{display:block;margin:10px 0 3px;font-weight:600}
.admin-picker-side input[type=text],.admin-picker-side select{width:100%;max-width:100%}
.admin-picker-side .admin-about{margin:0 0 8px;color:#646970;word-break:break-word}
.admin-picker-foot{display:flex;justify-content:flex-end;gap:8px;padding:10px 16px;border-top:1px solid #dcdcde}
.admin-picker-more{margin:4px 0 0}
.admin-picker [hidden]{display:none!important}
@media (max-width:782px){.admin-picker{inset:0}.admin-picker-body{flex-direction:column}.admin-picker-side{width:auto;border-left:0;border-top:1px solid #dcdcde;max-height:45%}}
`;

function style() {
    if (document.getElementById('admin-media-style')) return;
    const sheet = document.createElement('style');
    sheet.id = 'admin-media-style';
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
 * An address a picture or a link may have: one on the web or on this site, as the page's address reads it. Anything
 * else (`javascript:`, `data:`, an address that can't be read) is no address.
 */
export function address(url: unknown): string {
    if (typeof url !== 'string' || url === '') return '';
    try {
        const read = new URL(url, window.location.href);
        return read.protocol === 'https:' || read.protocol === 'http:' ? read.href : '';
    } catch {
        return '';
    }
}

/** The address of the page now shown, without what follows a `#`. */
const here = () => window.location.href.replace(/#.*/, '');

/**
 * Whether the browser's document was loaded at another address than the page now shown: the person came to this
 * page from inside the admin. A browser takes a content security policy with a document, and the admin names the
 * site a page's pictures come from only in the document of such a page, so a document that was loaded elsewhere
 * may refuse them. Where a browser doesn't say where its document was loaded, the answer is no.
 */
function cameFromElsewhere(): boolean {
    const loaded = performance.getEntriesByType?.('navigation')[0]?.name;

    return !!loaded && loaded.replace(/#.*/, '') !== here();
}

/** Whether someone is at work in the page, as far as can be told: they stand in one of its boxes. */
const atWork = () => /^(INPUT|TEXTAREA|SELECT|IFRAME)$/.test(document.activeElement?.nodeName ?? '');

/** Whether this document is on its way out: the page was asked to load afresh. */
let leaving = false;

// A picture this file drew was refused by the document's content security policy. When it was drawn with the page
// (a list's tiles, a form's file as it stands), the document was loaded elsewhere and nobody stands in a box of
// the page, the page is loaded afresh: its own document names where its pictures come from. That happens once:
// the document is then this page's own, and a picture it still refuses comes from a site that is named nowhere.
// A picture that comes later (the chooser's, a file just sent) never loads the page afresh, since what the person
// was doing would be lost: the chooser says what to do. Nothing is kept for any of this, in the browser or on the
// server.
document.addEventListener('securitypolicyviolation', (event) => {
    if (event.effectiveDirective !== 'img-src' || !event.blockedURI || !cameFromElsewhere()) return;
    const refused = (among: string) =>
        Array.from(document.querySelectorAll<HTMLImageElement>(among)).filter((picture) => picture.src.startsWith(event.blockedURI));
    if (refused('img[data-with-page]').length > 0 && !atWork()) {
        // Asked for once, however many pictures were refused: a second asking would end the first.
        if (!leaving) window.location.reload();
        leaving = true;
        return;
    }
    for (const picture of refused('.admin-picker img')) {
        const said = picture.closest('.admin-picker')?.querySelector('[role=status]');
        if (said) said.textContent = 'Pictures show here once this page is loaded again. Save your changes first.';
    }
});

/** A size in words: `2 MB`. */
export function bytes(count: number): string {
    const units = ['B', 'KB', 'MB', 'GB'];
    let size = count;
    let unit = 0;
    while (size >= 1024 && unit < units.length - 1) {
        size /= 1024;
        unit += 1;
    }

    return `${unit === 0 || size >= 10 || Number.isInteger(size) ? Math.round(size) : size.toFixed(1)} ${units[unit]}`;
}

/** The smallest picture of a file that fills a tile, or nothing when it isn't a picture. */
function thumbnail(file: Attachment): string {
    if (!file.picture) return '';
    const sizes = Array.isArray(file.sizes) ? file.sizes : [];
    const small = sizes.find((size) => size.width >= 150 || size.height >= 150) ?? sizes[sizes.length - 1];

    return address(small?.url ?? file.url);
}

/** A sheet of paper with a folded corner: the picture of a file that isn't one. */
function sheet(): SVGElement {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('viewBox', '0 0 48 60');
    svg.setAttribute('aria-hidden', 'true');
    const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
    path.setAttribute('d', 'M4 0h28l12 12v44a4 4 0 0 1-4 4H4a4 4 0 0 1-4-4V4a4 4 0 0 1 4-4zm27 3v10h10z');
    svg.append(path);

    return svg;
}

/**
 * What a tile shows of a file: its picture, or a sheet of paper with its name. `withPage` says that the tile is
 * drawn as the page is, and not later, while someone is at work in it.
 */
function face(file: Attachment | undefined, title: string, withPage = false): HTMLElement {
    const picture = file ? thumbnail(file) : '';
    if (file && picture) {
        return element('img', {
            src: picture,
            alt: file.alt || title,
            loading: 'lazy',
            decoding: 'async',
            ...(withPage ? { 'data-with-page': '' } : {}),
        });
    }

    return element('span', { class: 'admin-file' }, sheet(), file?.name || title);
}

function titleOf(row: Row): string {
    return row.file?.title || Object.values(row.cells)[0] || row.id;
}

// ---------------------------------------------------------------------------------------------------------------
// A list as a grid of tiles
// ---------------------------------------------------------------------------------------------------------------

export interface GridOptions {
    rows: Row[];
    /** The list's address inside the admin: a tile leads to `{base}/{id}/edit`. */
    base: string;
    /** Whether this person may open a record's edit screen at all. */
    editable: boolean;
    /** The name of the tick box each tile carries for the list's bulk actions, when it has any. */
    select: string | null;
    empty: string;
}

/** Draws the rows as tiles, WordPress's media grid. Each tile's tick box belongs to the form the grid stands in. */
export function grid(host: HTMLElement, options: GridOptions): Mounted {
    style();
    if (options.rows.length === 0) {
        host.replaceChildren(element('p', { class: 'admin-grid-empty' }, options.empty));
        return { destroy: () => host.replaceChildren() };
    }
    const list = element('ul', { class: 'admin-grid' });
    for (const row of options.rows) {
        const title = titleOf(row);
        const tile = element('li', { class: 'admin-tile' });
        if (options.select) {
            tile.append(
                element('input', { type: 'checkbox', name: options.select, value: row.id, 'aria-label': `Select ${title}` }),
            );
        }
        const inside = face(row.file, title, true);
        if (options.editable && !row.locked) {
            tile.append(
                element(
                    'a',
                    { href: `${options.base}/${encodeURIComponent(row.id)}/edit`, 'aria-label': `Edit ${title}`, title },
                    inside,
                ),
            );
        } else {
            tile.append(element('span', { title }, inside));
        }
        list.append(tile);
    }
    host.replaceChildren(list);

    return { destroy: () => host.replaceChildren() };
}

// ---------------------------------------------------------------------------------------------------------------
// Uploads
// ---------------------------------------------------------------------------------------------------------------

/** The session's token, which the page sends with every change: the server refuses an upload without it. */
function token(): string {
    const cookie = document.cookie.split('; ').find((pair) => pair.startsWith('XSRF-TOKEN='));
    try {
        return cookie ? decodeURIComponent(cookie.slice('XSRF-TOKEN='.length)) : '';
    } catch {
        return '';
    }
}

interface Sending {
    /** How far the file has gone, from 0 to 1. */
    progress(done: number): void;
}

/**
 * How long to wait before sending a file again that found no place: a copy takes only so many uploads at once, and
 * answers 429 to one more. Five more tries over half a minute, then the person is told.
 *
 * The copy answers such an upload at once, while the file is still being sent, and closes the connection. A
 * browser may then report a lost connection and no answer at all, and a proxy in front may answer 502 for the
 * copy that hung up on it. Both are tried again the same way: a file that had not been sent whole was not kept.
 * A connection lost after the whole file was sent is not: the file may have been taken, and the answer lost.
 */
const AGAIN_AFTER = [1000, 2000, 4000, 8000, 16000];

/** How long a request is given to end by itself once a refusal's status has arrived, in milliseconds. */
const EARLY = 3000;

/**
 * Sends one file. Resolves with the row of the record it became, or rejects with what to tell the person. A file
 * that finds no place among the uploads on their way, or whose connection is lost, is sent again after a wait, a
 * few times.
 */
function send(url: string, file: File, sending: Sending): { done: Promise<Row>; stop(): void } {
    let request: XMLHttpRequest | null = null;
    let waiting: ReturnType<typeof setTimeout> | undefined;
    let stopped: (() => void) | null = null;
    const done = new Promise<Row>((resolve, reject) => {
        stopped = () => reject(new Error('Stopped.'));
        const attempt = (tries: number) => {
            const sent = new XMLHttpRequest();
            request = sent;
            sent.open('POST', url);
            sent.responseType = 'text';
            sent.setRequestHeader('Accept', 'application/json');
            sent.setRequestHeader('X-Requested-With', 'XMLHttpRequest');
            const proof = token();
            if (proof) sent.setRequestHeader('X-XSRF-TOKEN', proof);
            // Whether the whole file has been sent: how far the upload had come when it was last heard of.
            // (Not the upload's `load`: Firefox does not fire it when the connection is lost before an answer.)
            // Where an engine can't say how long the upload is, it counts as sent whole: the side on which no
            // file is sent a second time.
            let whole = false;
            sent.upload.addEventListener('progress', (event) => {
                if (event.lengthComputable && event.total > 0) sending.progress(event.loaded / event.total);
                whole = event.loaded >= event.total;
            });
            // Whether this try has had its answer, and the status of an answer that came early.
            let over = false;
            let early = 0;
            let unended: ReturnType<typeof setTimeout> | undefined;
            const answered = (status: number, text: string) => {
                if (over) return;
                over = true;
                clearTimeout(unended);
                let answer: { row?: Row; error?: string } = {};
                try {
                    const read: unknown = JSON.parse(text);
                    if (read && typeof read === 'object') answer = read as typeof answer;
                } catch {
                    // Not the upload's own answer: said below by its status.
                }
                // No status is a connection that was lost while the file was being sent.
                const again = status === 429 || status === 502 || !status;
                if (status === 201 && answer.row && typeof answer.row.id === 'string') {
                    resolve(answer.row);
                } else if (again && tries < AGAIN_AFTER.length) {
                    sending.progress(0);
                    waiting = setTimeout(() => attempt(tries + 1), AGAIN_AFTER[tries]);
                } else if (status === 429) {
                    reject(new Error('Too many uploads are on their way. Try this file again in a moment.'));
                } else if (again) {
                    reject(new Error('The connection was lost, or the site had no place for this upload. Try again.'));
                } else if (status < 0) {
                    reject(new Error('The connection was lost after this file was sent. Look whether it is there before you send it again.'));
                } else if (typeof answer.error === 'string' && answer.error) {
                    reject(new Error(answer.error));
                } else if (status === 413) {
                    reject(new Error(`${file.name} exceeds the maximum upload size for this site.`));
                } else if (status === 401 || status === 419) {
                    reject(new Error('You are signed out. Sign in again, and upload the file again.'));
                } else if (status === 403) {
                    reject(new Error('Sorry, you are not allowed to upload files.'));
                } else {
                    reject(new Error('The file could not be uploaded. Try again.'));
                }
            };
            sent.addEventListener('load', () => answered(sent.status, sent.responseText));
            // A refusal can come while the file is still being sent: the server reads no upload for someone who
            // was signed out meanwhile, and answers at once. What a browser then does with the request differs:
            // one hands the answer on, one reports a lost connection, one never ends the request. So a refusal's
            // status is noted as it arrives, and said if the request then fails, or has not ended a moment later.
            sent.addEventListener('readystatechange', () => {
                if (over || early || sent.readyState < 2 || sent.status < 400) return;
                early = sent.status;
                unended = setTimeout(() => {
                    answered(early, '');
                    sent.abort();
                }, EARLY);
            });
            sent.addEventListener('error', () => answered(early || (whole ? -1 : 0), ''));
            sent.addEventListener('abort', () => {
                if (!over) reject(new Error('Stopped.'));
            });
            const form = new FormData();
            form.append('file', file, file.name);
            sent.send(form);
        };
        attempt(0);
    });

    return {
        done,
        stop: () => {
            // Between two tries there is no request to stop, only the wait for the next.
            clearTimeout(waiting);
            request?.abort();
            stopped?.();
        },
    };
}

export interface UploaderOptions {
    /** Where a file is sent: `{base}/upload`. */
    url: string;
    uploads: Uploads;
    /** The resource's address inside the admin, for a link to each new record's edit screen. */
    base: string;
    /** Whether this person may open the records they add. */
    edits: boolean;
    /** Told each record as it is added. */
    onAdded?(row: Row): void;
}

/**
 * The place to drop files on, as WordPress's: a dashed box, a button that opens the file chooser, the largest
 * file taken, and under it a line for each file with how far it has gone and what became of it. Files go one
 * after another, so a slow line carries one at a time, and one page holds one of the two places a person has
 * among the uploads on their way.
 */
export function uploader(host: HTMLElement, options: UploaderOptions): Mounted {
    style();
    const max = Number.isFinite(options.uploads.max_bytes) ? options.uploads.max_bytes : 0;
    const accept = (Array.isArray(options.uploads.accept) ? options.uploads.accept : [])
        .filter((one) => /^[a-z0-9]{1,10}$/.test(one))
        .map((one) => `.${one}`)
        .join(',');
    const input = element('input', { type: 'file', multiple: '', hidden: '', ...(accept ? { accept } : {}) });
    const choose = element('button', { type: 'button', class: 'button button-hero' }, 'Select Files');
    const drop = element(
        'div',
        { class: 'admin-drop' },
        element('h2', {}, 'Drop files to upload'),
        element('p', {}, 'or'),
        element('p', {}, choose),
        input,
    );
    const lines = element('ul', { class: 'admin-uploads', 'aria-live': 'polite' });
    const frame = element(
        'div',
        { class: 'admin-upload' },
        drop,
        element('p', { class: 'admin-upload-max' }, `Maximum upload file size: ${bytes(max)}.`),
        lines,
    );
    host.replaceChildren(frame);

    let gone = false;
    let sending: { stop(): void } | null = null;
    const waiting: { file: File; line: HTMLLIElement; said: HTMLElement; bar: HTMLProgressElement }[] = [];

    const next = () => {
        if (gone || sending) return;
        const one = waiting.shift();
        if (!one) return;
        const { file, line, said, bar } = one;
        const sent = send(options.url, file, { progress: (done) => (bar.value = Math.round(done * 100)) });
        sending = sent;
        sent.done
            .then((row) => {
                bar.remove();
                const title = titleOf(row);
                line.firstElementChild?.replaceWith(
                    row.file && thumbnail(row.file)
                        ? element('img', { src: thumbnail(row.file), alt: '' })
                        : element('span', { class: 'admin-thumb' }),
                );
                said.replaceChildren(
                    options.edits && !row.locked
                        ? element('a', { href: `${options.base}/${encodeURIComponent(row.id)}/edit` }, 'Edit')
                        : 'Uploaded',
                );
                line.querySelector('.admin-name')?.replaceChildren(title);
                options.onAdded?.(row);
            })
            .catch((problem: unknown) => {
                bar.remove();
                line.classList.add('is-error');
                said.setAttribute('role', 'alert');
                said.textContent = problem instanceof Error ? problem.message : 'The file could not be uploaded.';
            })
            .finally(() => {
                sending = null;
                next();
            });
    };

    const take = (files: FileList | null | undefined) => {
        for (const file of Array.from(files ?? [])) {
            const bar = element('progress', { max: '100', value: '0', 'aria-label': `Uploading ${file.name}` });
            const said = element('span', { class: 'admin-said' });
            const line = element(
                'li',
                {},
                element('span', { class: 'admin-thumb' }),
                element('span', { class: 'admin-name' }, file.name),
                bar,
                said,
            );
            lines.append(line);
            // A file too large is said at once, with nothing of it sent. The server measures again.
            if (max > 0 && file.size > max) {
                bar.remove();
                line.classList.add('is-error');
                said.setAttribute('role', 'alert');
                said.textContent = `${file.name} exceeds the maximum upload size for this site.`;
                continue;
            }
            waiting.push({ file, line, said, bar });
        }
        next();
    };

    choose.addEventListener('click', () => input.click());
    input.addEventListener('change', () => {
        take(input.files);
        input.value = '';
    });
    const over = (event: DragEvent) => {
        event.preventDefault();
        drop.classList.add('is-over');
    };
    drop.addEventListener('dragenter', over);
    drop.addEventListener('dragover', over);
    drop.addEventListener('dragleave', () => drop.classList.remove('is-over'));
    drop.addEventListener('drop', (event) => {
        event.preventDefault();
        drop.classList.remove('is-over');
        take(event.dataTransfer?.files);
    });

    return {
        destroy() {
            gone = true;
            sending?.stop();
            frame.remove();
        },
    };
}

// ---------------------------------------------------------------------------------------------------------------
// The chooser
// ---------------------------------------------------------------------------------------------------------------

export interface PickOptions {
    /** The library's address inside the admin: its rows are read from `{pick}/pick`. */
    pick: string;
    /** What the library takes, when this person may add to it from here. */
    uploads?: Uploads | null;
    /** The dialog's heading and its button: "Add Media" and "Insert into post", or a field's own. */
    heading?: string;
    button?: string;
    /** Whether the person chooses how a picture is shown: its text, its size and its side. */
    placing?: boolean;
}

interface Page {
    rows: Row[];
    filters: { key: string; label: string; options: [string, string][] }[];
    page: number;
    pages: number;
}

async function page(base: string, asked: { s: string; filters: Record<string, string>; paged: number }): Promise<Page> {
    const query = new URLSearchParams();
    if (asked.s) query.set('s', asked.s);
    for (const [key, value] of Object.entries(asked.filters)) if (value) query.set(`filter[${key}]`, value);
    if (asked.paged > 1) query.set('paged', String(asked.paged));
    const answer = await fetch(`${base}/pick?${query.toString()}`, {
        headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
        credentials: 'same-origin',
    });
    if (!answer.ok) throw new Error(answer.status === 403 ? 'Sorry, you are not allowed to see the library.' : 'The library could not be read.');
    const read = (await answer.json()) as Partial<Page>;

    return {
        rows: Array.isArray(read.rows) ? read.rows.filter((row) => row && typeof row.id === 'string' && row.file) : [],
        filters: Array.isArray(read.filters) ? read.filters : [],
        page: Number(read.page) || 1,
        pages: Number(read.pages) || 1,
    };
}

/**
 * Opens the library in a dialog, as WordPress's "Add Media" does: its files to choose from, a tab to upload more,
 * and beside them the chosen file with how its picture is to be shown. Resolves with the choice, or with nothing
 * when the dialog is closed.
 */
export function pick(options: PickOptions): Promise<Picked | null> {
    style();
    const heading = options.heading ?? 'Add Media';
    const placing = options.placing ?? true;

    return new Promise((resolve) => {
        const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        const close = element('button', { type: 'button', class: 'admin-picker-close', 'aria-label': 'Close dialog' }, '×');
        const uploadTab = element('button', { type: 'button', role: 'tab' }, 'Upload files');
        const libraryTab = element('button', { type: 'button', role: 'tab' }, 'Media Library');
        const search = element('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search media' });
        const tools = element('div', { class: 'admin-picker-tools' }, search);
        const tiles = element('ul', { class: 'admin-grid', 'aria-label': 'Media Library' });
        const said = element('p', { class: 'admin-about', role: 'status' });
        const more = element('button', { type: 'button', class: 'button admin-picker-more' }, 'Load more');
        const library = element('div', {}, tools, said, tiles, more);
        const upload = element('div', { hidden: '' });
        const main = element('div', { class: 'admin-picker-main' }, upload, library);
        const side = element('div', { class: 'admin-picker-side', hidden: '' });
        const insert = element('button', { type: 'button', class: 'button button-primary button-large' }, options.button ?? 'Insert into post');
        insert.disabled = true;
        const dialog = element(
            'div',
            { class: 'admin-picker', role: 'dialog', 'aria-modal': 'true', 'aria-label': heading, tabindex: '-1' },
            element('div', { class: 'admin-picker-head' }, element('h1', {}, heading), close),
            element('div', { class: 'admin-picker-tabs', role: 'tablist' }, uploadTab, libraryTab),
            element('div', { class: 'admin-picker-body' }, main, side),
            element('div', { class: 'admin-picker-foot' }, insert),
        );
        const back = element('div', { class: 'admin-picker-back' });

        let asked = { s: '', filters: {} as Record<string, string>, paged: 1 };
        let pages = 1;
        let chosen: Row | null = null;
        let reading = 0;
        let drewFilters = false;
        let uploading: Mounted | null = null;
        // What the person set for the chosen file.
        let placed: { alt: string; align: Picked['align']; size: string } = { alt: '', align: 'none', size: 'full' };

        const finish = (picked: Picked | null) => {
            uploading?.destroy();
            document.removeEventListener('keydown', keys, true);
            dialog.remove();
            back.remove();
            opener?.focus();
            resolve(picked);
        };
        function keys(event: KeyboardEvent) {
            if (event.key === 'Escape') {
                event.stopPropagation();
                finish(null);
                return;
            }
            if (event.key !== 'Tab') return;
            // The dialog keeps the keyboard while it is open.
            const stops = Array.from(
                dialog.querySelectorAll<HTMLElement>('a[href],button:not([disabled]),input:not([hidden]),select,[tabindex="0"]'),
            ).filter((stop) => stop.offsetParent !== null);
            const [first, last] = [stops[0], stops[stops.length - 1]];
            if (!first || !last) return;
            if (event.shiftKey && (document.activeElement === first || document.activeElement === dialog)) {
                event.preventDefault();
                last.focus();
            } else if (!event.shiftKey && document.activeElement === last) {
                event.preventDefault();
                first.focus();
            }
        }

        const show = (tab: 'upload' | 'library') => {
            uploadTab.setAttribute('aria-selected', String(tab === 'upload'));
            libraryTab.setAttribute('aria-selected', String(tab === 'library'));
            upload.hidden = tab !== 'upload';
            library.hidden = tab !== 'library';
        };

        const details = () => {
            insert.disabled = chosen === null;
            if (!chosen?.file) {
                side.hidden = true;
                side.replaceChildren();
                return;
            }
            const file = chosen.file;
            const title = titleOf(chosen);
            const about = [file.name, file.picture && file.width && file.height ? `${file.width} by ${file.height} pixels` : '']
                .filter(Boolean)
                .join(' · ');
            const shown = thumbnail(file);
            side.replaceChildren(
                element('h2', {}, 'Attachment Details'),
                ...(shown ? [element('img', { src: shown, alt: '' })] : [element('span', { class: 'admin-file' }, sheet())]),
                element('p', { class: 'admin-about' }, element('strong', {}, title), element('br'), about),
            );
            if (placing && file.picture) {
                const alt = element('input', { type: 'text', id: 'admin-picker-alt', value: placed.alt });
                alt.addEventListener('input', () => (placed.alt = alt.value));
                const align = element('select', { id: 'admin-picker-align' });
                for (const [value, label] of [['none', 'None'], ['left', 'Left'], ['center', 'Center'], ['right', 'Right']] as const) {
                    align.append(element('option', { value }, label));
                }
                align.value = placed.align;
                align.addEventListener('change', () => (placed.align = align.value as Picked['align']));
                const size = element('select', { id: 'admin-picker-size' });
                for (const one of Array.isArray(file.sizes) ? file.sizes : []) {
                    size.append(element('option', { value: one.name }, `${one.label} – ${one.width} × ${one.height}`));
                }
                size.append(
                    element('option', { value: 'full' }, file.width && file.height ? `Full Size – ${file.width} × ${file.height}` : 'Full Size'),
                );
                size.value = placed.size;
                if (size.value !== placed.size) size.value = 'full';
                placed.size = size.value;
                size.addEventListener('change', () => (placed.size = size.value));
                side.append(
                    element('label', { for: 'admin-picker-alt' }, 'Alt Text'),
                    alt,
                    element('label', { for: 'admin-picker-align' }, 'Alignment'),
                    align,
                    element('label', { for: 'admin-picker-size' }, 'Size'),
                    size,
                );
            }
            side.hidden = false;
        };

        const choose = (row: Row, button: HTMLButtonElement) => {
            for (const pressed of tiles.querySelectorAll('button[aria-pressed=true]')) pressed.setAttribute('aria-pressed', 'false');
            button.setAttribute('aria-pressed', 'true');
            chosen = row;
            // A medium picture is what WordPress offers first; the file's own text is where its text starts.
            const sizes = Array.isArray(row.file?.sizes) ? row.file.sizes : [];
            placed = {
                alt: row.file?.alt ?? '',
                align: 'none',
                size: sizes.some((size) => size.name === 'medium') ? 'medium' : (sizes[sizes.length - 1]?.name ?? 'full'),
            };
            details();
        };

        const tile = (row: Row, first = false) => {
            const title = titleOf(row);
            const button = element('button', { type: 'button', 'aria-pressed': 'false', 'aria-label': title, title }, face(row.file, title));
            button.addEventListener('click', () => choose(row, button));
            button.addEventListener('dblclick', () => insert.click());
            const item = element('li', { class: 'admin-tile' }, button);
            if (first) tiles.prepend(item);
            else tiles.append(item);

            return button;
        };

        const read = (fresh: boolean) => {
            const mine = ++reading;
            if (fresh) asked = { ...asked, paged: 1 };
            said.textContent = 'Loading…';
            page(options.pick, asked)
                .then((got) => {
                    if (mine !== reading) return;
                    if (fresh) tiles.replaceChildren();
                    pages = got.pages;
                    for (const row of got.rows) tile(row);
                    said.textContent = tiles.children.length === 0 ? 'No media files found.' : '';
                    more.hidden = asked.paged >= pages;
                    if (!drewFilters) {
                        drewFilters = true;
                        for (const offered of got.filters) {
                            if (typeof offered?.key !== 'string' || !Array.isArray(offered.options)) continue;
                            const select = element('select', { 'aria-label': `Filter by ${offered.key}` }, element('option', { value: '' }, String(offered.label)));
                            for (const option of offered.options) {
                                if (Array.isArray(option)) select.append(element('option', { value: String(option[0]) }, String(option[1])));
                            }
                            select.addEventListener('change', () => {
                                asked = { ...asked, filters: { ...asked.filters, [offered.key]: select.value } };
                                read(true);
                            });
                            search.before(select);
                        }
                    }
                })
                .catch((problem: unknown) => {
                    if (mine !== reading) return;
                    said.textContent = problem instanceof Error ? problem.message : 'The library could not be read.';
                    more.hidden = true;
                });
        };

        let typing = 0;
        search.addEventListener('input', () => {
            window.clearTimeout(typing);
            typing = window.setTimeout(() => {
                asked = { ...asked, s: search.value.trim() };
                read(true);
            }, 300);
        });
        more.addEventListener('click', () => {
            asked = { ...asked, paged: asked.paged + 1 };
            read(false);
        });
        close.addEventListener('click', () => finish(null));
        back.addEventListener('click', () => finish(null));
        uploadTab.addEventListener('click', () => show('upload'));
        libraryTab.addEventListener('click', () => show('library'));
        insert.addEventListener('click', () => {
            if (!chosen?.file) return;
            const file = chosen.file;
            const sized = (Array.isArray(file.sizes) ? file.sizes : []).find((size) => size.name === placed.size);
            finish({
                id: chosen.id,
                file,
                size: sized
                    ? { name: sized.name, url: sized.url, width: sized.width, height: sized.height }
                    : { name: 'full', url: file.url, width: file.width, height: file.height },
                align: placed.align,
                alt: placing ? placed.alt : file.alt,
            });
        });

        if (options.uploads) {
            uploading = uploader(upload, {
                url: `${options.pick}/upload`,
                uploads: options.uploads,
                base: options.pick,
                edits: false,
                // A file just added is the one meant: it is shown first in the library, chosen.
                onAdded: (row) => {
                    if (!row.file) return;
                    said.textContent = '';
                    show('library');
                    const button = tile(row, true);
                    choose(row, button);
                    button.focus();
                },
            });
        } else {
            uploadTab.hidden = true;
        }

        document.body.append(back, dialog);
        document.addEventListener('keydown', keys, true);
        show('library');
        dialog.focus();
        read(true);
    });
}

// ---------------------------------------------------------------------------------------------------------------
// A form's attachment field
// ---------------------------------------------------------------------------------------------------------------

export interface FieldOptions {
    id: string;
    label: string;
    /** The record's id, or empty. */
    value: string;
    /** The file the value names, as the form was given it. */
    shown: Attachment | null;
    disabled: boolean;
    /** The library, when this person may choose from it. */
    library: { pick?: string; uploads?: Uploads | null } | null;
    onChange(value: string): void;
}

/** A form's file: what it is now, and, where the form lets it be changed, the library to choose another from. */
export function field(host: HTMLElement, options: FieldOptions): Mounted {
    style();
    const frame = element('div', { class: 'admin-attachment', id: options.id, role: 'group', 'aria-label': options.label });
    let value = options.value;
    let shown = options.shown;
    // The file the form came with is drawn with the page; one chosen afterwards is not.
    let withPage = true;

    const draw = () => {
        const parts: (Node | string)[] = [];
        if (shown) {
            const url = address(shown.url);
            if (shown.picture && url) {
                // The largest of the smaller sizes is enough for a preview; the file itself is what it links to.
                const sizes = Array.isArray(shown.sizes) ? shown.sizes : [];
                const preview = address(sizes[sizes.length - 1]?.url) || url;
                const picture = element('img', {
                    src: preview,
                    alt: shown.alt || shown.title,
                    ...(withPage ? { 'data-with-page': '' } : {}),
                });
                parts.push(element('a', { href: url, target: '_blank', rel: 'noopener noreferrer' }, picture));
            } else {
                const name = shown.name || shown.title;
                parts.push(
                    element('span', { class: 'admin-file' }, sheet(), url ? element('a', { href: url, target: '_blank', rel: 'noopener noreferrer' }, name) : name),
                );
            }
        }
        const pickFrom = options.library?.pick;
        if (!options.disabled && pickFrom) {
            const choose = element('button', { type: 'button', class: 'button' }, value ? 'Replace' : 'Select');
            choose.addEventListener('click', () => {
                void pick({
                    pick: pickFrom,
                    uploads: options.library?.uploads ?? null,
                    heading: options.label,
                    button: 'Select',
                    placing: false,
                }).then((picked) => {
                    if (!picked) return;
                    value = picked.id;
                    shown = picked.file;
                    options.onChange(value);
                    draw();
                });
            });
            const buttons = element('div', { class: 'admin-attachment-buttons' }, choose);
            if (value) {
                const remove = element('button', { type: 'button', class: 'button-link button-link-delete' }, 'Remove');
                remove.addEventListener('click', () => {
                    value = '';
                    shown = null;
                    options.onChange(value);
                    draw();
                });
                buttons.append(remove);
            }
            parts.push(buttons);
        }
        frame.replaceChildren(...parts);
    };
    draw();
    withPage = false;
    host.replaceChildren(frame);

    return { destroy: () => frame.remove() };
}
