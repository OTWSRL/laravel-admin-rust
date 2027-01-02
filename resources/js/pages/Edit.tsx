import { Head, router, useForm, usePage } from '@inertiajs/react';
import { Block, cx, FormField as Row, FormTable, Notice, PASSWORD, PasswordBox, PasswordRow, SubmitButton, asTyped } from '../kit';
import { useEffect, useLayoutEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { useAutosave, type Said } from '../autosave';
import { digits } from '../digits';
import { AdminNotice, headed } from '../layout';
import { keepsWords } from '../leaving';
import { merge, type Merged } from '../meanwhile';
import { usePreview } from '../preview';
import { sure } from '../sure';
import { type Action, type FormField, type Kept, type Library, type NewRecord, type OnSite, pageOf, type SharedProps } from '../types';
import { holds } from '../when';
import { momentOf } from '../zone';

interface Props extends NewRecord {
    resource: { slug: string; label: string; noun: [string, string] };
    /** The record being edited, or null when adding one. */
    id: string | null;
    /** A fingerprint of the record as the form shows it, which a save sends back. Absent when adding. */
    seen?: string;
    /** Where the form is saved to, for a form that isn't a record on a list: a person's own profile. */
    action?: string;
    /** Where the editor for formatted text is fetched from, when the form has such a field. */
    editor?: string | null;
    /** Whether this person saves the HTML they write as they wrote it. Anyone else's is filtered. */
    unfiltered?: boolean;
    /** The admin's library of files, when a field of this form can use it. */
    library?: Library | null;
    /** For the form that adds a record beside its list: how that list is shown, as the query of its address. */
    beside?: string;
    /** What packages show of a person under the form, drawn by the file `src`. */
    sections?: { src: string };
    /** What this person may do to the record itself, beside saving it: delete it, say. */
    actions?: Action[];
    /** Whether each change here takes the person's own password. */
    password?: boolean;
    /** What the resource shows under the form of this record, drawn by the file `src`. */
    card?: { src: string };
    /** What there is beside this record, for a resource that keeps its earlier versions. */
    history?: Kept;
    /** Where this record is seen on the site, for a resource whose records have a page there. */
    site?: OnSite;
}

interface ControlProps {
    field: FormField;
    value: string;
    invalid: boolean;
    describedBy: string | undefined;
    onChange(value: string): void;
}

/** A choice of a lookup: the value, and the name it is shown by. */
type Choice = [string, string];

/** What the form remembers for a lookup: choices that it held before, which may be none of those that the server sent now. */
interface Remembered {
    known: Choice[];
    remember(choice: Choice | undefined): void;
}

/** What the editor's own file gives the page. */
interface EditorFile {
    mount(
        host: HTMLElement,
        options: {
            id: string;
            label: string;
            value: string;
            disabled: boolean;
            invalid: boolean;
            describedBy?: string;
            filtered: boolean;
            writing?: { start: number; end: number };
            media?: () => Promise<unknown>;
            onChange(html: string): void;
        },
    ): { invalid(invalid: boolean): void; destroy(): void };
}

/**
 * Formatted text. The editor is a file of its own, fetched here and nowhere else. Until it has come, and if it
 * never does, the field is a plain box holding the text's HTML, which saves just the same.
 */
function RichText({
    field,
    value,
    invalid,
    describedBy,
    onChange,
    src,
    filtered,
    library,
}: ControlProps & { src: string | null; filtered: boolean; library: Library | null }) {
    const host = useRef<HTMLDivElement>(null);
    const mounted = useRef<ReturnType<EditorFile['mount']> | null>(null);
    const [ready, setReady] = useState(false);
    // The editor is started once and keeps calling: what it calls is always the form as it is now.
    const latest = useRef({ value, onChange, invalid });
    latest.current = { value, onChange, invalid };

    useEffect(() => {
        if (!src) return;
        let gone = false;
        (import(/* @vite-ignore */ src) as Promise<EditorFile>)
            .then((file) => {
                if (gone || !host.current) return;
                // Someone may be writing in the plain box already. The editor takes its place under
                // their hands, on its Text tab: what they wrote is its text as they wrote it, and the
                // cursor stays where it was.
                const box = document.activeElement;
                const writing =
                    box instanceof HTMLTextAreaElement && box.id === `field-${field.key}`
                        ? { start: box.selectionStart, end: box.selectionEnd }
                        : undefined;
                mounted.current = file.mount(host.current, {
                    id: `field-${field.key}`,
                    label: field.label,
                    value: latest.current.value,
                    disabled: field.disabled,
                    invalid: latest.current.invalid,
                    describedBy,
                    filtered,
                    writing,
                    // "Add Media": the chooser is a file of its own, fetched when the button is first pressed.
                    media: library?.pick
                        ? () =>
                              (import(/* @vite-ignore */ library.src) as Promise<{ pick(options: object): Promise<unknown> }>).then(
                                  (file) => file.pick({ pick: library.pick, uploads: library.uploads ?? null }),
                              )
                        : undefined,
                    onChange: (html) => latest.current.onChange(html),
                });
                setReady(true);
            })
            // Without the editor the plain box stays.
            .catch(() => undefined);

        return () => {
            gone = true;
            mounted.current?.destroy();
            mounted.current = null;
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [src]);
    useEffect(() => mounted.current?.invalid(invalid), [invalid, ready]);

    return (
        <>
            <div ref={host} className="rich-text" />
            {!ready && (
                <textarea
                    id={`field-${field.key}`}
                    name={field.key}
                    className="large-text code"
                    rows={12}
                    aria-invalid={invalid || undefined}
                    aria-describedby={describedBy}
                    disabled={field.disabled || undefined}
                    value={value}
                    onChange={(event) => onChange(event.target.value)}
                />
            )}
        </>
    );
}

/** How long the search box waits after the last key before it asks, in milliseconds. */
const SEARCH_WAIT = 250;
/** The longest text the search box takes, and the most choices a lookup shows: the server's own two limits. */
const SEARCH_MAX = 100;
const CHOICES_MAX = 100;

/**
 * The choices of the lookup field `key` in what the server answered a search with, or null when the answer
 * isn't this form's fields: a sign-in page, a refusal, another screen, or anything that isn't shaped as choices.
 */
function choicesIn(answer: unknown, component: string, key: string): [string, string][] | null {
    if (typeof answer !== 'object' || answer === null) return null;
    const page = answer as { component?: unknown; props?: unknown };
    if (page.component !== component || typeof page.props !== 'object' || page.props === null) return null;
    const fields = (page.props as { fields?: unknown }).fields;
    if (!Array.isArray(fields)) return null;
    const field = fields.find(
        (one): one is { options: unknown[] } =>
            typeof one === 'object' && one !== null && one.key === key && one.type === 'lookup' && Array.isArray(one.options),
    );
    if (!field) return null;
    const pair = (one: unknown): one is [string, string] =>
        Array.isArray(one) && one.length === 2 && typeof one[0] === 'string' && typeof one[1] === 'string';

    return field.options.every(pair) ? field.options.slice(0, CHOICES_MAX) : null;
}

/**
 * One of many choices, found by searching. The form came with one page of them. Typing in the box asks the
 * form's own address for its fields again, with the field's key and the text, and shows the choices that come
 * back. Nothing else of the page is asked for or changed: not the address, not the history, not what was typed
 * into the other fields. The choice made so far stays on the list whatever is searched for next. Its name is kept by
 * the form, since the box is gone while a condition hides it.
 */
function Lookup({ field, value, invalid, describedBy, onChange, known, remember }: ControlProps & Remembered) {
    const { component, version } = usePage();
    const first = field.options ?? [];
    const [found, setFound] = useState<[string, string][] | null>(null);
    const [text, setText] = useState('');
    const [said, setSaid] = useState('');
    // Each search has a number. Only the newest one's answer is shown, whenever the others arrive.
    const turn = useRef(0);
    const waiting = useRef<number | undefined>(undefined);
    /** The search that is on its way, by its words. */
    const flying = useRef<{ wanted: string; stop: AbortController } | null>(null);
    useEffect(
        () => () => {
            window.clearTimeout(waiting.current);
            flying.current?.stop.abort();
        },
        [],
    );

    const ask = (typed: string) => {
        window.clearTimeout(waiting.current);
        // No longer than the box takes, however the text got into it.
        const wanted = typed.trim().slice(0, SEARCH_MAX);
        // Enter just after the wait is over, say: the same would be asked twice.
        if (flying.current?.wanted === wanted) return;
        flying.current?.stop.abort();
        flying.current = null;
        const mine = ++turn.current;
        if (wanted === '') {
            // An empty box shows what the form came with.
            setFound(null);
            setSaid('');
            return;
        }
        const stop = new AbortController();
        flying.current = { wanted, stop };
        const query = new URLSearchParams({ lookup: field.key, s: wanted });
        fetch(`${window.location.pathname}?${query}`, {
            signal: stop.signal,
            credentials: 'same-origin',
            headers: {
                Accept: 'text/html, application/xhtml+xml',
                'X-Requested-With': 'XMLHttpRequest',
                'X-Inertia': 'true',
                'X-Inertia-Version': version ?? '',
                'X-Inertia-Partial-Component': component,
                'X-Inertia-Partial-Data': 'fields',
            },
        })
            .then((response) => (response.ok ? response.json() : null))
            .then((answer: unknown) => {
                if (mine !== turn.current) return;
                const choices = choicesIn(answer, component, field.key);
                if (choices === null) {
                    setSaid('The search could not be run. Reload the page and try again.');
                    return;
                }
                setFound(choices);
                setSaid(
                    choices.length === 0
                        ? 'Nothing found.'
                        : choices.length >= CHOICES_MAX
                          ? `The first ${CHOICES_MAX} found. Type more to narrow them.`
                          : `${choices.length} found.`,
                );
            })
            .catch(() => {
                if (mine === turn.current) setSaid('The search could not be run. Reload the page and try again.');
            })
            .finally(() => {
                if (mine === turn.current) flying.current = null;
            });
    };

    const listed = found ?? first;
    // The value the form holds is always one of the choices shown: by the name it was chosen under, by the name
    // the form came with, or, when the resource sent neither, by the value itself.
    const held =
        value === '' || listed.some(([option]) => option === value)
            ? null
            : ([...known, ...first].find(([option]) => option === value) ?? ([value, value] as Choice));
    const shown = held ? [held, ...listed] : listed;
    const id = `field-${field.key}`;

    return (
        <span className="admin-lookup">
            {!field.disabled && (
                <input
                    id={`${id}-search`}
                    type="search"
                    className="regular-text"
                    placeholder="Search…"
                    aria-label={`Search ${field.label}`}
                    aria-controls={id}
                    autoComplete="off"
                    maxLength={SEARCH_MAX}
                    value={text}
                    onChange={(event) => {
                        const typed = event.target.value;
                        setText(typed);
                        window.clearTimeout(waiting.current);
                        waiting.current = window.setTimeout(() => ask(typed), SEARCH_WAIT);
                    }}
                    onKeyDown={(event) => {
                        // Enter searches at once. It doesn't save the form the box stands in.
                        if (event.key !== 'Enter') return;
                        event.preventDefault();
                        ask(text);
                    }}
                />
            )}
            <select
                id={id}
                name={field.key}
                aria-invalid={invalid || undefined}
                aria-describedby={describedBy}
                disabled={field.disabled || undefined}
                value={value}
                onChange={(event) => {
                    const picked = event.target.value;
                    remember(shown.find(([option]) => option === picked));
                    onChange(picked);
                }}
            >
                {/* A box that holds nothing stands on "none", whether or not one has to be chosen:
                    otherwise it would show its first choice, which the form doesn't hold. */}
                {(!field.required || value === '') && <option value="">—</option>}
                {shown.map(([option, label]) => (
                    <option key={option} value={option}>
                        {label}
                    </option>
                ))}
            </select>
            {!field.disabled && (
                // Read out when it changes. Not a second `status` beside the screen's own notice.
                <span className="admin-lookup-said" aria-live="polite">
                    {said}
                </span>
            )}
        </span>
    );
}

/** The key of a problem that belongs to the whole form and not to one field. */
const FORM = '_form';

function Control({ field, value, invalid, describedBy, onChange, ...remembered }: ControlProps & Remembered) {
    const shared = {
        id: `field-${field.key}`,
        name: field.key,
        'aria-invalid': invalid || undefined,
        'aria-describedby': describedBy,
        disabled: field.disabled || undefined,
    };
    switch (field.type) {
        case 'textarea':
            return (
                <textarea
                    {...shared}
                    className="large-text"
                    rows={5}
                    maxLength={field.max}
                    value={value}
                    onChange={(event) => onChange(event.target.value)}
                />
            );
        case 'select':
            return (
                <select {...shared} value={value} onChange={(event) => onChange(event.target.value)}>
                    {(!field.required || value === '') && <option value="">—</option>}
                    {/* A record may hold a value that is no option any more. The box shows what the form
                        holds and sends, as itself: never its first choice in that value's place. */}
                    {value !== '' && !field.options?.some(([option]) => option === value) && (
                        <option value={value}>{value}</option>
                    )}
                    {field.options?.map(([option, label]) => (
                        <option key={option} value={option}>
                            {label}
                        </option>
                    ))}
                </select>
            );
        case 'lookup':
            return <Lookup field={field} value={value} invalid={invalid} describedBy={describedBy} onChange={onChange} {...remembered} />;
        case 'checkbox':
            return (
                <input
                    {...shared}
                    type="checkbox"
                    checked={value === '1'}
                    onChange={(event) => onChange(event.target.checked ? '1' : '')}
                />
            );
        case 'datetime':
            return (
                <input
                    {...shared}
                    type="datetime-local"
                    value={value}
                    onChange={(event) => onChange(event.target.value)}
                />
            );
        default: {
            const number = digits(field);

            return (
                <input
                    {...shared}
                    className={number?.width ?? 'regular-text'}
                    type={number ? 'text' : field.type}
                    inputMode={number?.keys}
                    maxLength={field.max}
                    // A browser must not offer the administrator's own saved password for someone else.
                    autoComplete={field.type === 'password' ? 'new-password' : 'off'}
                    value={value}
                    onChange={(event) => onChange(event.target.value)}
                />
            );
        }
    }
}

/**
 * The value under `key`, when the record has one of its own. A plain lookup would also find what every object
 * inherits: `constructor`, `toString`, and whatever a key named `__proto__` points at.
 */
function own(record: Record<string, string | undefined>, key: string): string | undefined {
    return Object.prototype.hasOwnProperty.call(record, key) ? record[key] : undefined;
}

/** The key of a refusal that says that somebody else has saved the record since the form was drawn. */
const STALE = '_stale';

/** What is asked of whoever saves over somebody else's change to the same fields, and names them. */
const listed = (labels: string[]) => [labels.slice(0, -1).join(', '), ...labels.slice(-1)].filter(Boolean).join(' and ');

/**
 * What the form opens with. The file behind a field may be gone: then the field is empty where another can be chosen, and so is
 * what is saved, though nobody took it off.
 */
function opening({ fields, values, library }: Pick<Props, 'fields' | 'values' | 'library'>): Record<string, string> {
    const gone = library?.pick
        ? fields.filter((field) => field.type === 'attachment' && !field.disabled && !field.attachment && own(values, field.key))
        : [];

    return gone.length === 0 ? values : { ...values, ...Object.fromEntries(gone.map((field) => [field.key, ''])) };
}

/**
 * A resource's add or edit screen. The form starts afresh whenever the record it shows has changed, as after a save. What was
 * typed into a form of the record as it was would otherwise be sent again, as a change to the record as it is now. A form that
 * comes back with what was wrong with it stays, whatever the record is by then, and so does the mark of the record it was drawn
 * from. One that is refused because somebody else saved the record first stays too, and goes on as a form of the record as it is
 * now, with what this person typed still in it.
 */
export default function Edit(props: Props) {
    const { sections, card, ...form } = props;
    // The form that adds a record goes on as that of the draft an autosave made of it: the same form, with what is
    // being typed into it.
    const goesOn = useRef<{ seen?: string; key: string }>({ key: 'new' });
    const keyOf = (seen: string | undefined) => (seen === undefined || seen === goesOn.current.seen ? goesOn.current.key : seen);
    const { errors } = usePage<SharedProps>().props;
    const drawn = useRef(props);
    if (props.id === drawn.current.id && own(errors, STALE) !== undefined)
        goesOn.current = { seen: props.seen, key: keyOf(drawn.current.seen) };
    if (props.id !== drawn.current.id || Object.keys(errors).length === 0 || own(errors, STALE) !== undefined) drawn.current = props;
    const { seen } = drawn.current;

    return (
        <>
            <EditForm
                key={keyOf(seen)}
                {...form}
                seen={seen}
                becomes={(seen) => {
                    goesOn.current = { seen, key: 'new' };
                }}
            />
            {[card, sections].map(
                (shown, index) =>
                    shown && (
                        <div className="wrap" key={index}>
                            <Block key={JSON.stringify(shown)} src={shown.src} draw="sections" options={shown} />
                        </div>
                    ),
            )}
        </>
    );
}

/** The parts of the edit screen of the record `id`, as an open form asks for them. Its own script draws nothing of the rest. */
async function screenOf(address: string, component: string, version: string | null): Promise<Partial<Props>> {
    const answer = await fetch(address, {
        credentials: 'same-origin',
        // The page this is asked for is the one the form is about to be.
        referrer: address,
        headers: {
            Accept: 'text/html, application/xhtml+xml',
            'X-Requested-With': 'XMLHttpRequest',
            'X-Inertia': 'true',
            'X-Inertia-Version': version ?? '',
            'X-Inertia-Partial-Component': component,
            'X-Inertia-Partial-Data':
                'resource,fields,values,id,seen,actions,history,site,editor,unfiltered,library,boxes,password,card,sections',
        },
    });
    const page = answer.ok ? ((await answer.json()) as { component?: string; props?: Partial<Props> }) : {};
    if (page.component !== component || !page.props?.seen) throw new Error(String(answer.status));

    return page.props;
}

/** WordPress's form table, one row for each field, or the narrow form of its Categories screen, beside a list. */
export function EditForm(props: Props & { becomes?(seen: string): void }) {
    const { resource, id, seen, action, editor, unfiltered, library, boxes, beside: list, actions, password: asks } = props;
    const values = opening(props);
    const page = usePage<SharedProps>();
    const { admin, errors: said } = page.props;
    const { name, root } = admin;
    const form = useForm({ values });
    useEffect(() => {
        keepsWords(form.isDirty);
        return () => keepsWords(false);
    }, [form.isDirty]);
    const [password, setPassword] = useState('');
    /** By each lookup's key: what was chosen in it, and what it held when somebody else's save changed the choices. */
    const [known, setKnown] = useState<ReadonlyMap<string, Choice[]>>(new Map());
    const remember = (key: string, choice: Choice | undefined) =>
        choice && setKnown((all) => new Map(all).set(key, [choice, ...(all.get(key) ?? [])]));
    // What was wrong with the form as it was last sent is said until it is sent again.
    const [before, setBefore] = useState<typeof said>();
    const errors = form.errors as Record<string, string | undefined>;
    const base = `${root}/${resource.slug}`;
    const singular = headed(resource.noun[0]);
    const title = id === null ? `Add ${singular}` : `Edit ${singular}`;
    // The fields that show for the choices made. The server asks the same of what it is sent.
    const showing = new Map<string, string>();
    const fields = props.fields.filter((field) => {
        const shows = holds(field.when, showing);
        if (shows) showing.set(field.key, own(form.data.values, field.key) ?? '');
        return shows;
    });
    // A value the button that was pressed chose for a field, over what its box holds: Publish, on a
    // screen whose status is still Draft.
    const chosen = useRef<Record<string, string>>({});

    // The values the form was drawn with: a field that still holds its own takes the draft's.
    const first = useRef(values);
    const current = useRef(id);
    current.current = id;
    const autosave = useAutosave({
        told: action === undefined && list === undefined ? props.history : undefined,
        base,
        id,
        values: form.data.values,
        became: async (draft) => {
            const address = `${base}/${encodeURIComponent(draft)}/edit`;
            const screen = await screenOf(address, page.component, page.version);
            props.becomes?.(screen.seen!);
            form.setData((data) => ({
                values: Object.fromEntries(
                    Object.entries(screen.values ?? {}).map(([key, value]) => {
                        const typed = own(data.values, key);
                        return [key, typed === undefined || typed === own(first.current, key) ? value : typed];
                    }),
                ),
            }));
            router.replace({
                url: address,
                props: (now: object) => ({ ...now, ...screen }),
                preserveState: true,
                preserveScroll: true,
            });
            // Drawn as the draft's by now, or in a moment.
            for (let tries = 0; tries < 40 && current.current === null; tries++) await new Promise((next) => setTimeout(next, 50));
        },
    });
    // Somebody else has saved the record since: what this person typed goes on in the form of the record as it is now. `turns`
    // counts how often each field that a file draws was handed something else, and so has to be drawn again.
    const [over, setOver] = useState<(Merged & { turns: Record<string, number> }) | null>(null);
    const was = useRef({ fields: props.fields, values });
    const isStale = own(said, STALE) !== undefined;
    useLayoutEffect(() => {
        const now = { fields: props.fields, values };
        if (isStale) {
            const merged = merge(was.current, now, form.data.values, over?.both ?? []);
            for (const { key, type, options } of was.current.fields)
                if (type === 'lookup') remember(key, options?.find(([option]) => option === own(form.data.values, key)));
            form.setDefaults({ values });
            form.setData({ values: merged.values });
            // An editor and a chosen file hold more than their value says, and stay while there is nothing else to show.
            const as = (field: FormField | undefined) => JSON.stringify(field);
            const stays = (field: FormField) =>
                (field.type === 'richtext' || field.type === 'attachment') &&
                own(merged.values, field.key) === own(form.data.values, field.key) &&
                (merged.mine.includes(field.key) || as(field) === as(was.current.fields.find(({ key }) => key === field.key)));
            const turns = props.fields.map((field) => [field.key, (over?.turns[field.key] ?? 0) + (stays(field) ? 0 : 1)]);
            setOver({ ...merged, turns: Object.fromEntries(turns) });
        }
        was.current = now;
    }, [seen, isStale && said]);
    // Once the save that was refused is over, and what the form holds is drawn.
    const [compares, setCompares] = useState<boolean>();
    const told = useRef(over);
    useEffect(() => {
        if (over === told.current || form.processing) return;
        told.current = over;
        void autosave.beside(values).then(setCompares);
    }, [over, form.processing]);
    /** Those of `fields` that both changed, and that would be saved over the other's. */
    const taken = (pressed: Record<string, string>) =>
        fields.filter((field) => {
            const mine = own(pressed, field.key) ?? own(form.data.values, field.key) ?? '';
            return over?.both.includes(field.key) && mine !== (field.type === 'box' ? '' : (own(values, field.key) ?? ''));
        });
    const preview = usePreview({
        base,
        id,
        now: autosave.now,
        empty: () => id === null && !autosave.typed(),
        // Its status is no part of what a page shows, and a password no part of what anybody is told.
        stale: () =>
            fields
                .filter((field) => !field.disabled && !field.status && field.type !== 'password')
                .filter((field) => !props.history?.keeps.includes(field.key))
                .filter((field) => (own(form.data.values, field.key) ?? '') !== (own(values, field.key) ?? ''))
                .map((field) => field.label),
    });
    // While a save waits for an autosave that is on its way.
    const [held, setHeld] = useState(false);
    const saving = form.processing || held;

    const submit = (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        const pressed = chosen.current;
        chosen.current = {};
        const labels = taken(pressed).map((field) => field.label);
        if (labels.length === 0) return press(pressed);
        void sure(`Somebody else changed ${listed(labels)} as well. Save yours in their place?`).then((yes) => yes && pressing.current(pressed));
    };
    const press = (pressed: Record<string, string>) => {
        if (held) return;
        const waits = autosave.flying();
        setHeld(waits);
        const rested = autosave.rest();
        if (!waits) return send(pressed);
        void rested.then(() => {
            setHeld(false);
            sending.current(pressed);
        });
    };
    const send = (pressed: Record<string, string>) => {
        const mark = autosave.mark();
        let saved = false;
        form.clearErrors();
        setBefore(said);
        // Passwords leave the form once it is sent, whether or not it was accepted.
        const emptied = (from: Record<string, string>) => {
            const passwords = props.fields.filter((field) => field.type === 'password');
            return { values: { ...from, ...Object.fromEntries(passwords.map((field) => [field.key, ''])) } };
        };
        const forget = () => {
            setPassword('');
            form.setData((data) => emptied(data.values));
        };
        // A password goes as a JSON string, quotes included. The server trims every other string it reads, and
        // would trim a password's own spaces too.
        form.transform((data) => ({
            // What this form showed, so that the server can tell a form drawn before someone else's change.
            ...(seen === undefined ? {} : { seen }),
            ...(asks && { password: asTyped(password) }),
            ...(mark !== null && { autosave: mark }),
            values: Object.fromEntries(
                fields.map((field) => {
                    const value = own(pressed, field.key) ?? own(data.values, field.key) ?? '';
                    return [field.key, field.type === 'password' && value !== '' ? JSON.stringify(value) : value];
                }),
            ),
        }));
        if (list !== undefined)
            // The list stays as it is shown, and the form is empty again once the record is on it.
            form.post(base + list, { preserveScroll: true, onSuccess: () => form.setData({ values }), onFinish: forget });
        else {
            const ends = {
                onSuccess: () => {
                    saved = true;
                    // What was sent is stored, so there is nothing in it to lose.
                    form.setDefaults(emptied(form.data.values));
                    setOver(null);
                },
                onFinish: () => {
                    forget();
                    autosave.goOn(saved);
                },
            };
            if (id === null) form.post(base, ends);
            else form.put(action ?? `${base}/${encodeURIComponent(id)}/edit`, { preserveScroll: true, ...ends });
        }
    };
    // What a save that had to wait calls is the form as it is by then.
    const sending = useRef(send);
    sending.current = send;
    const pressing = useRef(press);
    pressing.current = press;
    const others = taken({});

    /** One field's box, its problem and its help, without the row or the box round them. */
    const part = (field: FormField): Part => {
        const error = own(errors, field.key);
        const helpId = field.help ? `field-${field.key}-help` : undefined;
        const errorId = error ? `field-${field.key}-error` : undefined;
        const isOver = others.includes(field);
        const overId = isOver ? `field-${field.key}-over` : undefined;
        const turn = over?.turns[field.key] ?? 0;
        // The file that draws it, for a field this one doesn't draw.
        const isAttachment = field.type === 'attachment';
        const file = isAttachment ? library?.src : field.type === 'checklist' || field.type === 'tags' ? boxes : field.src;
        const props: ControlProps = {
            field,
            value: own(form.data.values, field.key) ?? '',
            invalid: Boolean(error),
            describedBy: [errorId, overId, helpId].filter(Boolean).join(' ') || undefined,
            onChange: (value) => form.setData((data) => ({ values: { ...data.values, [field.key]: value } })),
        };

        return {
            helpId,
            props,
            control:
                field.type === 'richtext' ? (
                    <RichText key={turn} {...props} src={editor ?? null} filtered={!unfiltered} library={library ?? null} />
                ) : file ? (
                    // Drawn again with what is wrong with it: what it holds is the form's. An attachment's words are
                    // its own.
                    <Block
                        key={`${turn} ${isAttachment ? '' : error}`}
                        src={file}
                        draw={isAttachment ? 'field' : field.type}
                        options={{ ...field, ...props, library, root, errors, id: `field-${field.key}` }}
                    />
                ) : (
                    <Control
                        {...props}
                        known={known.get(field.key) ?? []}
                        remember={(choice) => remember(field.key, choice)}
                    />
                ),
            problem:
                error || isOver ? (
                    <>
                        {error && (
                            <p className="field-error" id={errorId} role="alert">
                                {error}
                            </p>
                        )}
                        {isOver && (
                            <p className="description" id={overId}>
                                Somebody else changed this as well. What you see here is yours.
                            </p>
                        )}
                    </>
                ) : null,
        };
    };
    // Nobody changes some records here: the Administrator role, or what a program writes. There is nothing to save then.
    const fixed = id !== null && fields.every((field) => field.disabled);
    const save = fixed ? null : id === null ? title : `Update ${singular}`;
    const heading = fields.find((field) => field.place === 'title');
    // What may be done to the record itself, as links beside the button that saves: "Delete permanently".
    const beside =
        id === null
            ? null
            : (actions ?? []).map((offered) => (
                  <button
                      key={offered.key}
                      type="button"
                      className={offered.plain ? 'button' : 'button-link button-link-delete submitdelete'}
                      onClick={async () => {
                          const page = pageOf(offered, [id]);
                          if (page) return router.get(page);
                          if (offered.confirm && !(await sure(offered.confirm))) return;
                          router.post(
                              `${base}/bulk`,
                              { action: offered.key, ids: [id], ...(asks && { password: asTyped(password), on_form: true }) },
                              { onFinish: () => setPassword('') },
                          );
                      }}
                  >
                      {offered.label}
                  </button>
              ));

    const proof = asks && (
        <PasswordBox id="own-password" value={password} problem={said === before ? undefined : own(said, PASSWORD)} onChange={setPassword} />
    );
    const wrong = own(errors, FORM) && (
        <Notice type="error" role="alert">
            {own(errors, FORM)}
        </Notice>
    );
    if (list !== undefined)
        return (
            <form className="form-wrap" onSubmit={submit} noValidate>
                <h2>{title}</h2>
                {wrong}
                {fields.map((field) => {
                    const { control, problem, helpId } = part(field);
                    return (
                        <div className="form-field" key={field.key}>
                            <label htmlFor={`field-${field.key}`}>
                                <Label field={field} />
                            </label>
                            {control}
                            {problem}
                            <Help field={field} id={helpId} />
                        </div>
                    );
                })}
                <SubmitButton disabled={saving}>{save}</SubmitButton>
            </form>
        );
    const versions = `${base}/${encodeURIComponent(id ?? '')}/revisions`;
    const newer = id !== null && props.history?.autosave !== undefined && autosave.said === null && !over;
    const count = props.history?.revisions ?? 0;
    const revisions = props.history?.unread ? (
        'The revisions could not be read.'
    ) : count > 0 ? (
        <>
            Revisions: <b>{count.toLocaleString('en')}</b>{' '}
            <a href={versions}>
                <span aria-hidden="true">Browse</span> <span className="screen-reader-text">Browse revisions</span>
            </a>
        </>
    ) : null;
    const { at, previews } = props.site ?? {};
    const kept = (
        <>
            {(props.history?.keeps.length ?? 0) > 0 && <Autosaved said={autosave.said} />}
            {previews && <Autosaved said={preview.told} of="preview" />}
        </>
    );
    const look = previews ? (
        <button
            type="button"
            className="preview button"
            disabled={saving || preview.busy}
            aria-busy={preview.busy || undefined}
            onClick={() => void preview.open()}
        >
            {at === undefined || !props.history ? 'Preview' : 'Preview Changes'}
            <span className="screen-reader-text"> (opens in a new tab)</span>
        </button>
    ) : null;
    const permalink = at === undefined ? null : (
        <>
            <strong>Permalink:</strong> <a href={at}>{new URL(at, window.location.href).href}</a>
        </>
    );

    return (
        <div className="wrap">
            <Head title={`${title} · ${name}`} />
            <h1 className="wp-heading-inline">{title}</h1>
            {action === undefined && (
                <a className="page-title-action" href={base}>
                    All {resource.label}
                </a>
            )}
            <hr className="wp-header-end" />
            <AdminNotice seen={(record) => (record === id ? at : undefined)} noun={resource.noun[0]}>
                {over && (
                    <>
                        {over.lost.length > 0 && ` What you typed or chose in ${listed(over.lost)} can't be kept: this form doesn't take it any more.`}
                        {over.mine.length > 0 ? ` ${over.lost.length > 0 ? 'Everything else' : 'What you typed'} is still here. ` : ' The form shows it as it is now.'}
                        {over.mine.length > 0 && compares !== undefined && (
                            <a href={compares ? `${versions}?revision=autosave` : window.location.pathname} target="_blank">
                                {compares ? 'Compare the two' : 'See it as it is now'}
                                <span className="screen-reader-text"> (opens in a new tab)</span>
                            </a>
                        )}
                    </>
                )}
            </AdminNotice>
            {newer && (
                <Notice type="warning">
                    <p>
                        There is an autosave of this {resource.noun[0]} that is more recent than the version below.{' '}
                        <a href={`${versions}?revision=autosave`}>View the autosave</a>
                    </p>
                </Notice>
            )}
            {wrong}
            <form onSubmit={submit} noValidate>
                {heading ? (
                    <PostScreen
                        fields={fields}
                        heading={heading}
                        part={part}
                        save={save}
                        proof={proof}
                        beside={beside}
                        revisions={revisions}
                        kept={kept}
                        preview={look}
                        permalink={permalink}
                        saving={saving}
                        stored={id === null ? null : values}
                        press={(values) => {
                            chosen.current = values;
                        }}
                    />
                ) : (
                    <>
                        {permalink && <p>{permalink}</p>}
                        <FormTable>
                            {fields.map((field) => {
                                const { control, problem, helpId } = part(field);
                                return (
                                    <Row
                                        key={field.key}
                                        htmlFor={`field-${field.key}`}
                                        label={<Label field={field} />}
                                        description={field.help ?? undefined}
                                        descriptionId={helpId}
                                    >
                                        {control}
                                        {problem}
                                    </Row>
                                );
                            })}
                            {proof && <PasswordRow id="own-password">{proof}</PasswordRow>}
                        </FormTable>
                        {revisions && <p>{revisions}</p>}
                        {save !== null && <SubmitButton disabled={saving}>{save}</SubmitButton>}
                        {look}
                        {beside}
                        {kept}
                    </>
                )}
            </form>
        </div>
    );
}

/** What became of the last autosave, or of a preview, read out when it changes. Not a second `status` beside the screen's own notice. */
function Autosaved({ said, of = 'autosave' }: { said: Said | null; of?: 'autosave' | 'preview' }) {
    return (
        <p className={cx(`${of}-message`, said?.wrong && 'field-error')} aria-live="polite">
            {said?.text}
        </p>
    );
}

/** A field's label, with a word for a field that must be filled in. */
function Label({ field }: { field: FormField }) {
    return (
        <>
            {field.label}
            {field.required && <span className="description"> (required)</span>}
        </>
    );
}

/** A line of help under a field. */
function Help({ field, id }: { field: FormField; id: string | undefined }) {
    return field.help ? (
        <p className="description" id={id}>
            {field.help}
        </p>
    ) : null;
}

/** One field, ready to stand wherever the screen puts it. */
interface Part {
    helpId: string | undefined;
    props: ControlProps;
    control: ReactNode;
    problem: ReactNode;
}

/**
 * WordPress's post screen: the title large at the top with a line under it, the editor, a box for each other
 * field, and a column at the side whose first box holds the button that saves.
 */
function PostScreen({
    fields,
    heading,
    part,
    save,
    proof,
    beside,
    revisions,
    kept,
    preview,
    permalink,
    saving,
    stored,
    press,
}: {
    fields: FormField[];
    heading: FormField;
    part(field: FormField): Part;
    /** What the button that saves says, or null where nothing on the form can be changed. */
    save: string | null;
    /** The box for the person's own password, where each change takes it. */
    proof: ReactNode;
    /** What may be done to the record itself, shown beside the button that saves. */
    beside: ReactNode;
    /** How many earlier versions there are, and the way to them. */
    revisions: ReactNode;
    /** What became of the last autosave and of the last preview. */
    kept: ReactNode;
    /** The button that shows the site's page with what the form holds in it, where there is one. */
    preview: ReactNode;
    /** Where a visitor finds the record now, when they do. */
    permalink: ReactNode;
    saving: boolean;
    /** The record's values as the form was drawn, or null when one is being added. */
    stored: Record<string, string> | null;
    /** Tells the form which values the button being pressed chose. */
    press(values: Record<string, string>): void;
}) {
    const under = fields.filter((field) => field.place === 'under');
    // The editor and a file's own preview stand under the title without a box round them.
    const bare = (field: FormField) => field.type === 'richtext' || (field.type === 'attachment' && field.disabled);
    const editors = fields.filter((field) => field.place === 'row' && bare(field));
    const boxes = fields.filter((field) => field.place === 'row' && !bare(field));
    // The boxes at the side, in the order their first fields come.
    const sides: [string, FormField[]][] = [];
    for (const field of fields.filter((field) => field.place === 'side')) {
        const name = field.group ?? '';
        const box = sides.find(([known]) => known === name);
        if (box) box[1].push(field);
        else sides.push([name, [field]]);
    }
    if (sides.length === 0) sides.push(['Publish', []]);
    const top = part(heading);
    const buttons = publishing(sides[0]?.[1] ?? [], part, stored, save);

    return (
        <div id="poststuff">
            <div id="post-body" className="metabox-holder columns-2">
                <div id="post-body-content">
                    <div id="titlediv">
                        <div id="titlewrap">
                            <label className="screen-reader-text" htmlFor={`field-${heading.key}`}>
                                <Label field={heading} />
                            </label>
                            <input
                                id={`field-${heading.key}`}
                                name={heading.key}
                                type="text"
                                size={30}
                                spellCheck
                                autoComplete="off"
                                placeholder="Add title"
                                maxLength={heading.max}
                                aria-invalid={top.props.invalid || undefined}
                                aria-describedby={top.props.describedBy}
                                disabled={heading.disabled || undefined}
                                value={top.props.value}
                                onChange={(event) => top.props.onChange(event.target.value)}
                            />
                        </div>
                        {top.problem}
                        <Help field={heading} id={top.helpId} />
                        {permalink && (
                            <div className="inside">
                                <div className="edit-slug-box">{permalink}</div>
                            </div>
                        )}
                        {under.map((field) => {
                            const { control, problem, helpId } = part(field);
                            return (
                                <div className="inside" key={field.key}>
                                    <div className="edit-slug-box">
                                        <label htmlFor={`field-${field.key}`}>
                                            <strong>{field.label}:</strong>
                                        </label>{' '}
                                        {control}
                                        {problem}
                                        <Help field={field} id={helpId} />
                                    </div>
                                </div>
                            );
                        })}
                    </div>
                    {editors.map((field) => {
                        const { control, problem, helpId } = part(field);
                        return (
                            <div className="postarea" key={field.key}>
                                <label className="screen-reader-text" htmlFor={`field-${field.key}`}>
                                    <Label field={field} />
                                </label>
                                {control}
                                {problem}
                                <Help field={field} id={helpId} />
                            </div>
                        );
                    })}
                </div>
                <div id="postbox-container-1" className="postbox-container">
                    {sides.map(([name, inside], index) => (
                        <div className="postbox" id={index === 0 ? 'submitdiv' : undefined} key={name}>
                            <div className="postbox-header">
                                <h2 className="hndle">{name}</h2>
                            </div>
                            <div className="inside">
                                <div className={index === 0 ? 'submitbox' : undefined}>
                                    {index === 0 && (buttons.beside || preview) && (
                                        <div id="minor-publishing-actions">
                                            {buttons.beside && (
                                                <div id="save-action">
                                                    <button type="submit" className="button" disabled={saving}>
                                                        {buttons.beside}
                                                    </button>
                                                </div>
                                            )}
                                            {preview && <div id="preview-action">{preview}</div>}
                                            <div className="clear" />
                                        </div>
                                    )}
                                    <div className="misc-publishing-actions">
                                        {inside.map((field) => {
                                            const { control, problem, helpId } = part(field);
                                            return (
                                                <div className="misc-pub-section" key={field.key}>
                                                    <label
                                                        htmlFor={`field-${field.key}`}
                                                        // A box of its own is headed by the field's name already.
                                                        className={field.label === name ? 'screen-reader-text' : undefined}
                                                    >
                                                        <Label field={field} />:
                                                    </label>{' '}
                                                    {control}
                                                    {problem}
                                                    <Help field={field} id={helpId} />
                                                </div>
                                            );
                                        })}
                                        {index === 0 && revisions && (
                                            <div className="misc-pub-section misc-pub-revisions">{revisions}</div>
                                        )}
                                        {index === 0 && proof && (
                                            <div className="misc-pub-section">
                                                <label htmlFor="own-password">Your password:</label> {proof}
                                            </div>
                                        )}
                                    </div>
                                    {index === 0 && (
                                        <div id="major-publishing-actions">
                                            {kept}
                                            {beside && <div id="delete-action">{beside}</div>}
                                            {buttons.main !== null && (
                                                <div id="publishing-action">
                                                    <button
                                                        type="submit"
                                                        className="button button-primary button-large"
                                                        disabled={saving}
                                                        onClick={() => press(buttons.chooses)}
                                                    >
                                                        {buttons.main}
                                                    </button>
                                                </div>
                                            )}
                                            <div className="clear" />
                                        </div>
                                    )}
                                </div>
                            </div>
                        </div>
                    ))}
                </div>
                <div id="postbox-container-2" className="postbox-container">
                    {boxes.map((field) => {
                        const { control, problem, helpId } = part(field);
                        return (
                            <div className="postbox" key={field.key}>
                                <div className="postbox-header">
                                    <h2 className="hndle">
                                        <label htmlFor={`field-${field.key}`}>
                                            <Label field={field} />
                                        </label>
                                    </h2>
                                </div>
                                <div className="inside">
                                    {control}
                                    {problem}
                                    <Help field={field} id={helpId} />
                                </div>
                            </div>
                        );
                    })}
                </div>
            </div>
            <br className="clear" />
        </div>
    );
}

/**
 * WordPress's buttons for the Publish box, when one of its fields is the status of what the screen saves: what
 * the main button says and which status it chooses, and what the button beside it says, if there is one. The
 * button beside it saves the form as it stands.
 */
function publishing(
    inside: FormField[],
    part: (field: FormField) => Part,
    stored: Record<string, string> | null,
    save: string | null,
): { main: string | null; chooses: Record<string, string>; beside: string | null } {
    const field = inside.find((field) => field.status && field.type === 'select' && !field.disabled);
    if (!field?.status) return { main: save, chooses: {}, beside: null };
    const { draft, pending, published } = field.status;
    const offered = (value: string) => field.options?.some(([option]) => option === value) ?? false;
    const was = stored ? own(stored, field.key) : undefined;
    const now = part(field).props.value;
    // A date in the same box that lies ahead is when it will be published. One that is left empty stays as it is stored.
    const ahead = (at: (date: FormField) => string) =>
        inside.some((date) => date.type === 'datetime' && momentOf(at(date), date.zone) > Date.now());
    const held = (date: FormField) => (stored && own(stored, date.key)) ?? '';
    const isAhead = ahead((date) => part(date).props.value || held(date));
    // Once it is published, there is one button, and it saves the form as it stands. It says so where that takes the record
    // off the site until its date, or puts it there before.
    if (was === published) {
        const isOther = now === published && isAhead !== ahead(held);
        return { main: !isOther ? 'Update' : isAhead ? 'Schedule' : 'Publish', chooses: {}, beside: null };
    }
    const beside = now === pending ? 'Save as Pending' : now === draft ? 'Save Draft' : null;
    if (offered(published)) return { main: isAhead ? 'Schedule' : 'Publish', chooses: { [field.key]: published }, beside };
    if (offered(pending)) return { main: 'Submit for Review', chooses: { [field.key]: pending }, beside: now === draft ? 'Save Draft' : null };

    return { main: save, chooses: {}, beside: null };
}
