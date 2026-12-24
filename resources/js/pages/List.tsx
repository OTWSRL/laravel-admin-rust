import { Head, router, usePage } from '@inertiajs/react';
import { Block, Button, ListTable, TableNav, Views, type Column } from '../kit';
import type { FormEvent } from 'react';
import { AdminNotice } from '../layout';
import type { ListResource, ListRow, ListShown, NewRecord, SharedProps } from '../types';
import { EditForm } from './Edit';

interface Props {
    resource: ListResource;
    rows: ListRow[];
    shown: ListShown;
    /** Where the grid's own file is fetched from, when the list is shown as one. */
    blocks?: string | null;
    /** The form that adds a record, when it stands beside this list. */
    adding?: NewRecord;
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

/** A resource's list: WordPress's list table, with its search box, sorting, paging and bulk actions. */
export default function List({ resource, rows, shown, blocks, adding }: Props) {
    const { name, root } = usePage<SharedProps>().props.admin;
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
    const editUrl = (row: ListRow) => `${base}/${encodeURIComponent(row.id)}/edit`;
    const singular = resource.noun[0].charAt(0).toUpperCase() + resource.noun[0].slice(1);

    const columns: Column<ListRow>[] = resource.columns.map((column) => {
        const current = shown.orderby === column.key ? (shown.order ?? 'asc') : undefined;
        return {
            key: column.key,
            label: column.label,
            numeric: column.numeric,
            // A second click on the sorted column turns the order around. A new sort starts at page one.
            sort: column.sortable
                ? {
                      url: url({ orderby: column.key, order: current === 'asc' ? 'desc' : 'asc', paged: 1 }),
                      current,
                  }
                : undefined,
            render: (row) => {
                const text = cell(row, column.key) || '—';
                if (column !== primary) return text;
                // A row that stands for a picture shows it small beside its title, as WordPress's list does.
                const small = row.file?.picture ? (row.file.sizes[0]?.url ?? row.file.url) : null;
                return (
                    <strong className={small ? 'has-media-icon' : undefined}>
                        {small && /^(https?:)?\//.test(small) && (
                            <span className="media-icon image-icon">
                                <img src={small} alt="" width={60} height={60} loading="lazy" />
                            </span>
                        )}
                        {resource.editable && !row.locked ? (
                            <a className="row-title" href={editUrl(row)} aria-label={`Edit ${text}`}>
                                {text}
                            </a>
                        ) : (
                            text
                        )}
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

    const runBulk = (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        const form = event.currentTarget;
        const data = new FormData(form);
        const action = String(data.get('action') ?? '');
        const ids = data.getAll('ids').map(String);
        const question = resource.bulk_actions.find((candidate) => candidate.key === action)?.confirm;
        if (question && ids.length > 0 && !window.confirm(question)) return;

        router.post(`${base}/bulk${queryOf(here)}`, { action, ids }, { preserveScroll: true, onFinish: () => form.reset() });
    };

    /** Runs one of the actions offered for a row alone on that row. */
    const runOn = (row: ListRow, action: ListResource['bulk_actions'][number]) => {
        if (action.confirm && !window.confirm(action.confirm)) return;
        router.post(`${base}/bulk${queryOf(here)}`, { action: action.key, ids: [row.id] }, { preserveScroll: true });
    };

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
    const table = (
        <form onSubmit={runBulk}>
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
                        select: hasBulk ? 'ids' : null,
                        empty: `No ${resource.noun[1]} found.`,
                    }}
                />
            ) : (
            <ListTable
                caption={resource.label}
                columns={columns}
                rows={rows}
                rowKey={(row) => row.id}
                rowActions={(row) => [
                    ...(resource.editable && !row.locked
                        ? [
                              <a key="edit" href={editUrl(row)}>
                                  Edit
                              </a>,
                          ]
                        : []),
                    ...(row.locked ? [] : resource.bulk_actions.filter((action) => action.row && !row.without?.includes(action.key))).map((action) => (
                        <button
                            key={action.key}
                            type="button"
                            className="button-link button-link-delete"
                            onClick={() => runOn(row, action)}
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
                              label: (row) => (primary && cell(row, primary.key)) || row.id,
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
            <AdminNotice />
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
        </div>
    );
}
