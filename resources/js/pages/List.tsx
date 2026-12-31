import { Head, router, usePage } from '@inertiajs/react';
import { Block, Button, ListTable, Notice, PASSWORD, PasswordBox, TableNav, Views, asTyped, type Column } from '../kit';
import { useState, type FormEvent } from 'react';
import { AdminNotice, headed } from '../layout';
import { sure } from '../sure';
import { useBare } from '../typed';
import { type Action, type ListResource, type ListRow, type ListShown, type NewRecord, pageOf, type SharedProps } from '../types';
import { EditForm } from './Edit';

interface Props {
    resource: ListResource;
    rows: ListRow[];
    shown: ListShown;
    /** Where the grid's own file is fetched from, when the list is shown as one. */
    blocks?: string | null;
    /** The form that adds a record, when it stands beside this list. */
    adding?: NewRecord;
    /** What the resource shows under the list, drawn by the file `src`. */
    card?: { src: string };
}

/** An action of a list that waits for the person's password. */
interface Waiting {
    action: Action;
    ids: string[];
}

/** The part of a list's address that says how it is shown. */
interface Address {
    view: string | null;
    filters: Record<string, string>;
    s: string;
    orderby: string | null;
    order: 'asc' | 'desc' | null;
    paged: number;
    /** `list`, where a list that has a grid is shown as a table. */
    mode: string | null;
}

/** A list's query string, with WordPress's names and only what differs from a plain visit. */
function queryOf({ view, filters, s, orderby, order, paged, mode }: Address): string {
    const query = new URLSearchParams();
    if (mode) query.set('mode', mode);
    if (view) query.set('view', view);
    for (const [key, value] of Object.entries(filters)) if (value) query.set(`filter[${key}]`, value);
    if (s) query.set('s', s);
    if (orderby) {
        query.set('orderby', orderby);
        query.set('order', order ?? 'asc');
    }
    if (paged > 1) query.set('paged', String(paged));
    const text = query.toString();

    return text ? `?${text}` : '';
}

/**
 * The text of a row's cell, when the row has one under that name. A plain lookup would also find what every object
 * inherits, such as `constructor`, and show it as the cell.
 */
function cell(row: { cells: Record<string, string> }, key: string): string | undefined {
    return own(row.cells, key);
}

/** The value under `key`, when the record has one of its own and not one every object inherits. */
function own(record: Record<string, string>, key: string): string | undefined {
    return Object.prototype.hasOwnProperty.call(record, key) ? record[key] : undefined;
}

/** The row that each row below the top stands under, by the row's id: the last one before it that is a step higher. */
function parentsOf(rows: ListRow[]): Map<string, ListRow> {
    const parents = new Map<string, ListRow>();
    const line: (ListRow | undefined)[] = [];
    for (const row of rows) {
        const level = row.level ?? 0;
        // What was deeper is over. A step that no row stands on stays empty, and names nothing.
        line.length = level;
        const parent = line[level - 1];
        if (parent) parents.set(row.id, parent);
        line.push(row);
    }

    return parents;
}

/** A resource's list: WordPress's list table, with its search box, sorting, paging and bulk actions. */
export default function List({ resource, rows, shown, blocks, adding, card }: Props) {
    const { admin, errors } = usePage<SharedProps>().props;
    const { name, root } = admin;
    /** What was asked for and waits for the person's password, and what they typed so far. */
    const [waiting, setWaiting] = useState<Waiting | null>(null);
    const [password, setPassword] = useState('');
    const isBare = useBare();
    const base = `${root}/${resource.slug}`;
    const here: Address = {
        view: shown.view,
        filters: shown.filters,
        s: shown.s,
        orderby: shown.orderby,
        order: shown.order,
        paged: shown.page,
        mode: shown.mode === 'list' ? 'list' : null,
    };
    const url = (change: Partial<Address>) => base + queryOf({ ...here, ...change });
    const [primary] = resource.columns;
    const editUrl = (row: ListRow) => `${base}/${encodeURIComponent(row.id)}/${resource.editable ? 'edit' : 'card'}`;
    /** Whether the row leads anywhere, and the word for it. */
    const opens = (row: ListRow) => !row.locked && !row.closed && (resource.editable || resource.viewable);
    /** Whether the row is offered an action, and a box where it is offered any. */
    const takes = (row: ListRow, action: ListResource['bulk_actions'][number]) =>
        !row.locked && !row.again && !row.without?.includes(action.key);
    const ticks = (row: ListRow) => resource.bulk_actions.some((action) => takes(row, action));
    const open = resource.editable ? 'Edit' : 'View';
    /** Where a visitor finds the row's record, when they do. */
    const seen = (row: ListRow | undefined) =>
        row?.at === undefined ? undefined : resource.site?.replace('{slug}', () => row.at!);
    const titled = (row: ListRow) => (primary && cell(row, primary.key)) || row.id;
    const singular = headed(resource.noun[0]);
    const parents = parentsOf(rows);
    /** The column the list stands by: the one that was asked for, or the one it opens with. */
    const sorted = shown.orderby ?? resource.columns.find((column) => column.sortable && column.opens_sorted)?.key;

    const columns: Column<ListRow>[] = resource.columns.map((column) => {
        const first = column.highest_first ? 'desc' : 'asc';
        const current = sorted === column.key ? (shown.order ?? first) : undefined;
        const next = current ? (current === 'asc' ? 'desc' : 'asc') : first;
        return {
            key: column.key,
            label: column.label,
            numeric: column.numeric,
            // A second click on the sorted column turns the order around. A new sort starts at page one.
            sort: column.sortable
                ? {
                      url: url({ orderby: column.key, order: next, paged: 1 }),
                      current,
                      hint: !current && column.highest_first ? 'Sort descending.' : undefined,
                  }
                : undefined,
            render: (row) => {
                const text = cell(row, column.key) || '—';
                if (column !== primary) return text;
                // A row that stands for a picture shows it small beside its title, as WordPress's list does.
                const small = row.file?.picture ? (row.file.sizes[0]?.url ?? row.file.url) : null;
                const parent = parents.get(row.id);
                return (
                    <strong className={small ? 'has-media-icon' : undefined}>
                        {small && /^(https?:)?\//.test(small) && (
                            <span className="media-icon image-icon">
                                <img src={small} alt="" width={60} height={60} loading="lazy" />
                            </span>
                        )}
                        {!!row.level && <span aria-hidden="true">{'— '.repeat(row.level)}</span>}
                        {opens(row) ? (
                            <a className="row-title" href={editUrl(row)} aria-label={`${open} ${text}`}>
                                {text}
                            </a>
                        ) : (
                            text
                        )}
                        {parent && <span className="screen-reader-text">, child of {titled(parent)}</span>}
                        {row.again && <span className="shown-again"> (from an earlier page)</span>}
                    </strong>
                );
            },
        };
    });

    const search = (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        const typed = String(new FormData(event.currentTarget).get('s') ?? '').trim();
        router.get(url({ s: typed, paged: 1 }));
    };

    const runBulk = async (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        const form = event.currentTarget;
        const data = new FormData(form);
        const action = String(data.get('action') ?? '');
        const ids = data.getAll('ids').map(String);
        const known = resource.bulk_actions.find((candidate) => candidate.key === action);
        const page = known && ids.length > 0 && pageOf(known, ids);
        if (page) return router.get(page);
        if (known?.confirm && ids.length > 0 && !(await sure(known.confirm))) return;
        if (resource.password && known && ids.length > 0) return setWaiting({ action: known, ids });

        // Without an answer the ticks stay, to be sent again.
        send(action, ids, { onSuccess: () => form.reset() });
    };

    const send = (action: string, ids: string[], ends?: { onSuccess?(): void; onFinish?(): void }, password?: string) =>
        router.post(
            `${base}/bulk${queryOf(here)}`,
            { action, ids, ...(password !== undefined && { password: asTyped(password) }) },
            {
                preserveScroll: true,
                ...ends,
                onSuccess: () => {
                    setWaiting(null);
                    ends?.onSuccess?.();
                },
            },
        );

    /** Runs one of the actions offered for a row alone on that row. */
    const runOn = async (row: ListRow, action: Action) => {
        const page = pageOf(action, [row.id]);
        if (page) return router.get(page);
        if (action.confirm && !(await sure(action.confirm))) return;
        if (resource.password) setWaiting({ action, ids: [row.id] });
        else send(action.key, [row.id]);
    };

    /** The box that asks for the password before what waits is done. */
    const asking = waiting && (
        <form
            noValidate
            onSubmit={(event) => {
                event.preventDefault();
                send(waiting.action.key, waiting.ids, { onFinish: () => setPassword('') }, password);
            }}
        >
            <Notice type="warning" inline>
                <p>
                    <label htmlFor="own-password">
                        Type your password to go on with <strong>{waiting.action.label}</strong> for {waiting.ids.length}{' '}
                        {resource.noun[waiting.ids.length === 1 ? 0 : 1]}.
                    </label>
                </p>
                <PasswordBox
                    id="own-password"
                    value={password}
                    problem={own(errors, PASSWORD)}
                    autoFocus
                    onChange={setPassword}
                />
                <p>
                    <Button type="submit" variant="primary">
                        {waiting.action.label}
                    </Button>{' '}
                    <Button
                        variant="link"
                        onClick={() => {
                            setPassword('');
                            setWaiting(null);
                        }}
                    >
                        Cancel
                    </Button>
                </p>
            </Notice>
        </form>
    );

    /** The drop-downs narrow the list as they stand when "Filter" is pressed, from its first page. */
    const filter = (form: HTMLFormElement) => {
        const data = new FormData(form);
        const filters = Object.fromEntries(
            resource.filters.map(({ key }) => [key, String(data.get(`filter-${key}`) ?? '')]),
        );
        router.get(url({ filters, paged: 1 }));
    };

    const nav = { total: shown.total, noun: resource.noun, page: shown.page, pages: shown.pages };
    const pageUrl = (paged: number) => url({ paged });
    const hasBulk = resource.bulk_actions.length > 0;
    const table = !isBare && (
        <form onSubmit={(event) => void runBulk(event)}>
            <TableNav {...nav} pageUrl={pageUrl}>
                {hasBulk && (
                    <>
                        <label className="screen-reader-text" htmlFor="bulk-action">
                            Select bulk action
                        </label>
                        <select id="bulk-action" name="action" defaultValue="">
                            <option value="">Bulk actions</option>
                            {resource.bulk_actions.map((action) => (
                                <option key={action.key} value={action.key}>
                                    {action.label}
                                </option>
                            ))}
                        </select>
                        <Button type="submit">Apply</Button>
                    </>
                )}
                {resource.filters.map((offered) => (
                    <span key={offered.key}>
                        <label className="screen-reader-text" htmlFor={`filter-${offered.key}`}>
                            Filter by {offered.key}
                        </label>
                        <select
                            id={`filter-${offered.key}`}
                            name={`filter-${offered.key}`}
                            // The key resets the choice when the list is opened with another.
                            key={own(shown.filters, offered.key) ?? ''}
                            defaultValue={own(shown.filters, offered.key) ?? ''}
                        >
                            <option value="">{offered.label}</option>
                            {offered.options.map(([value, label]) => (
                                <option key={value} value={value}>
                                    {label}
                                </option>
                            ))}
                        </select>
                    </span>
                ))}
                {resource.filters.length > 0 && (
                    <Button type="button" onClick={(event) => event.currentTarget.form && filter(event.currentTarget.form)}>
                        Filter
                    </Button>
                )}
            </TableNav>
            {blocks && shown.mode === 'grid' ? (
                <Block
                    // Drawn again whenever the page of rows is another.
                    key={rows.map((row) => row.id).join(' ')}
                    src={blocks}
                    draw="grid"
                    options={{
                        rows,
                        base,
                        editable: resource.editable,
                        select: 'ids',
                        ticks,
                        empty: `No ${resource.noun[1]} found.`,
                    }}
                />
            ) : (
            <ListTable
                caption={resource.label}
                columns={columns}
                rows={rows}
                rowKey={(row) => row.id}
                rowActions={(row) => row.again ? [] : [
                    ...(opens(row)
                        ? [
                              <a key="edit" href={editUrl(row)}>
                                  {open}
                              </a>,
                          ]
                        : []),
                    ...(seen(row) === undefined
                        ? []
                        : [
                              <a key="view" href={seen(row)} rel="bookmark" aria-label={`View “${titled(row)}”`}>
                                  {/* "View" is taken where it opens the row's own page of the admin. */}
                                  {opens(row) && !resource.editable ? 'View on site' : 'View'}
                              </a>,
                          ]),
                    ...(row.preview
                        ? [
                              // The site's own page, and no visit inside the admin.
                              <a
                                  key="preview"
                                  href={`${base}/${encodeURIComponent(row.id)}/preview`}
                                  aria-label={`Preview “${titled(row)}”`}
                                  onClick={(event) => event.stopPropagation()}
                              >
                                  Preview
                              </a>,
                          ]
                        : []),
                    ...resource.bulk_actions.filter((action) => action.row && takes(row, action)).map((action) => (
                        <button
                            key={action.key}
                            type="button"
                            className={action.plain ? 'button-link' : 'button-link button-link-delete'}
                            onClick={() => void runOn(row, action)}
                        >
                            {action.label}
                        </button>
                    )),
                ]}
                select={
                    hasBulk
                        ? {
                              name: 'ids',
                              value: (row) => row.id,
                              label: titled,
                              enabled: ticks,
                          }
                        : undefined
                }
                empty={`No ${resource.noun[1]} found.`}
            />
            )}
            <TableNav {...nav} pageUrl={pageUrl} />
        </form>
    );

    return (
        <div className="wrap">
            <Head title={`${resource.label} · ${name}`} />
            <h1 className="wp-heading-inline">{resource.label}</h1>
            {resource.creatable && (
                <a className="page-title-action" href={`${base}/new`}>
                    Add {singular}
                </a>
            )}
            {resource.grid && (
                <span className="view-switch">
                    {(['list', 'grid'] as const).map((mode) => (
                        <a
                            key={mode}
                            href={url({ mode: mode === 'list' ? 'list' : null, paged: 1 })}
                            className={`view-${mode}${shown.mode === mode ? ' current' : ''}`}
                            aria-current={shown.mode === mode ? 'page' : undefined}
                        >
                            <span className="screen-reader-text">{mode === 'list' ? 'List view' : 'Grid view'}</span>
                        </a>
                    ))}
                </span>
            )}
            {shown.s && (
                <span className="subtitle">
                    Search results for: <strong>{shown.s}</strong>
                </span>
            )}
            <hr className="wp-header-end" />
            <AdminNotice seen={(id) => seen(rows.find((row) => row.id === id))} noun={resource.noun[0]} />
            {asking}
            {resource.views.length > 0 && (
                <Views
                    label={`${resource.label} views`}
                    views={[
                        // A view starts at its first page, and keeps the search and the order.
                        { label: 'All', href: url({ view: null, paged: 1 }), current: shown.view === null },
                        ...resource.views.map((view) => ({
                            label: view.label,
                            href: url({ view: view.key, paged: 1 }),
                            count: view.count ?? undefined,
                            current: shown.view === view.key,
                        })),
                    ]}
                />
            )}
            {resource.searchable && (
                <form className="search-form" role="search" onSubmit={search}>
                    <p className="search-box">
                        <label className="screen-reader-text" htmlFor="list-search">
                            Search {resource.label}
                        </label>
                        {/* The key resets the box when the list is opened with another search. */}
                        <input type="search" id="list-search" name="s" key={shown.s} defaultValue={shown.s} />
                        <Button type="submit">Search {resource.label}</Button>
                    </p>
                </form>
            )}
            {adding ? (
                <div className="col-wrap">
                    <div className="col-left">
                        <EditForm {...adding} resource={resource} id={null} beside={queryOf(here)} />
                    </div>
                    <div className="col-right">{table}</div>
                </div>
            ) : (
                table
            )}
            {card && <Block key={JSON.stringify(card)} src={card.src} draw="sections" options={card} />}
        </div>
    );
}
