import { Head, useForm, usePage } from '@inertiajs/react';
import { FormField as Row, FormTable, Notice, SubmitButton } from '@otwdesign/admin-ui';
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { AdminNotice } from '../layout';
import type { FormField, SharedProps } from '../types';

interface Props {
    resource: { slug: string; label: string; noun: [string, string] };
    fields: FormField[];
    /** Each field's value. A password's is always empty. */
    values: Record<string, string>;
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
}

interface ControlProps {
    field: FormField;
    value: string;
    invalid: boolean;
    describedBy: string | undefined;
    onChange(value: string): void;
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
}: ControlProps & { src: string | null; filtered: boolean }) {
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
            <div ref={host} />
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

/** The key of a problem that belongs to the whole form and not to one field. */
const FORM = '_form';

function Control({ field, value, invalid, describedBy, onChange }: ControlProps) {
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
                    {!field.required && <option value="">—</option>}
                    {field.options?.map(([option, label]) => (
                        <option key={option} value={option}>
                            {label}
                        </option>
                    ))}
                </select>
            );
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
        default:
            return (
                <input
                    {...shared}
                    className="regular-text"
                    type={field.type}
                    maxLength={field.max}
                    // A browser must not offer the administrator's own saved password for someone else.
                    autoComplete={field.type === 'password' ? 'new-password' : 'off'}
                    value={value}
                    onChange={(event) => onChange(event.target.value)}
                />
            );
    }
}

/**
 * The value under `key`, when the record has one of its own. A plain lookup would also find what every object
 * inherits: `constructor`, `toString`, and whatever a key named `__proto__` points at.
 */
function own(record: Record<string, string | undefined>, key: string): string | undefined {
    return Object.prototype.hasOwnProperty.call(record, key) ? record[key] : undefined;
}

/**
 * A resource's add or edit screen. The form starts afresh whenever the record it shows has changed: after a save,
 * and when a save was refused because someone else changed the record first. What was typed into a form of the
 * record as it was would otherwise be sent again, as a change to the record as it is now.
 */
export default function Edit(props: Props) {
    return <EditForm key={props.seen ?? 'new'} {...props} />;
}

/** WordPress's form table, one row for each field. */
function EditForm({ resource, fields, values, id, seen, action, editor, unfiltered }: Props) {
    const { name, root } = usePage<SharedProps>().props.admin;
    const form = useForm({ values });
    const errors = form.errors as Record<string, string | undefined>;
    const base = `${root}/${resource.slug}`;
    const singular = resource.noun[0].charAt(0).toUpperCase() + resource.noun[0].slice(1);
    const title = id === null ? `Add ${singular}` : `Edit ${singular}`;

    const submit = (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        // Passwords leave the form once it is sent, whether or not it was accepted.
        const forget = () => {
            for (const field of fields) {
                if (field.type === 'password') form.setData((data) => ({ values: { ...data.values, [field.key]: '' } }));
            }
        };
        // A password goes as a JSON string, quotes included. The server trims every other string it reads, and
        // would trim a password's own spaces too.
        form.transform((data) => ({
            // What this form showed, so that the server can tell a form drawn before someone else's change.
            ...(seen === undefined ? {} : { seen }),
            values: Object.fromEntries(
                fields.map((field) => {
                    const value = own(data.values, field.key) ?? '';
                    return [field.key, field.type === 'password' && value !== '' ? JSON.stringify(value) : value];
                }),
            ),
        }));
        if (id === null) form.post(base, { onFinish: forget });
        else form.put(action ?? `${base}/${encodeURIComponent(id)}/edit`, { preserveScroll: true, onFinish: forget });
    };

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
            <AdminNotice />
            {own(errors, FORM) && (
                <Notice type="error" role="alert">
                    {own(errors, FORM)}
                </Notice>
            )}
            <form onSubmit={submit} noValidate>
                <FormTable>
                    {fields.map((field) => {
                        const error = own(errors, field.key);
                        const helpId = field.help ? `field-${field.key}-help` : undefined;
                        const errorId = error ? `field-${field.key}-error` : undefined;
                        return (
                            <Row
                                key={field.key}
                                htmlFor={`field-${field.key}`}
                                label={
                                    <>
                                        {field.label}
                                        {field.required && <span className="description"> (required)</span>}
                                    </>
                                }
                                description={field.help ?? undefined}
                                descriptionId={helpId}
                            >
                                {((control: ControlProps) =>
                                    field.type === 'richtext' ? (
                                        <RichText {...control} src={editor ?? null} filtered={!unfiltered} />
                                    ) : (
                                        <Control {...control} />
                                    ))({
                                    field,
                                    value: own(form.data.values, field.key) ?? '',
                                    invalid: Boolean(error),
                                    describedBy: [errorId, helpId].filter(Boolean).join(' ') || undefined,
                                    onChange: (value) =>
                                        form.setData((data) => ({ values: { ...data.values, [field.key]: value } })),
                                })}
                                {error && (
                                    <p className="field-error" id={errorId} role="alert">
                                        {error}
                                    </p>
                                )}
                            </Row>
                        );
                    })}
                </FormTable>
                <SubmitButton disabled={form.processing}>{id === null ? title : `Update ${singular}`}</SubmitButton>
            </form>
        </div>
    );
}
