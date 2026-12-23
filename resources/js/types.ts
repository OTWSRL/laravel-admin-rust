/** One item of the admin's menu, as the server shares it. */
export interface MenuItem {
    label: string;
    /** The path inside the admin; the empty path is the dashboard. */
    path: string;
    icon: string;
    order: number;
}

/** What every admin page receives. A guest gets the name and the root only. */
export interface AdminShared {
    name: string;
    /** The logo, as a path on this site: a guest is told it, for the sign-in page. */
    logo?: string;
    /** The footer's own line, when the site or the brand has one. */
    footer?: string;
    root: string;
    menu: MenuItem[];
    user: { name: string } | null;
    /** What the last action did, shown once at the top of the next screen. */
    notice: { kind: 'success' | 'error'; message: string } | null;
}

/** A resource's list, as its screen receives it. */
export interface ListResource {
    slug: string;
    label: string;
    /** What one row and several rows are called. */
    noun: [string, string];
    columns: { key: string; label: string; sortable: boolean; numeric: boolean }[];
    searchable: boolean;
    bulk_actions: { key: string; label: string; confirm: string | null }[];
    /** Whether the list has an "Add" button and each row an edit screen. */
    creatable: boolean;
    editable: boolean;
    /** The ways of narrowing the list, shown as links above it. */
    views: { key: string; label: string; count: number | null }[];
    /** The drop-downs that narrow the list: what each shows while nothing is chosen, and its choices. */
    filters: { key: string; label: string; options: [string, string][] }[];
}

/** One field of a resource's add and edit screens. */
export interface FormField {
    key: string;
    label: string;
    type: 'text' | 'email' | 'password' | 'textarea' | 'select' | 'lookup' | 'checkbox' | 'datetime' | 'richtext';
    /** A select's choices, as value and label. A lookup's are one page of many: its search box asks for another. */
    options?: [string, string][];
    required: boolean;
    max: number;
    help: string | null;
    /** Shown but not changeable. The server never reads a disabled field. */
    disabled: boolean;
    /** Where it stands on a screen laid out like WordPress's post screen. A screen is one when a field is its title. */
    place: 'row' | 'title' | 'under' | 'side';
    /** The box at the side it stands in, when its place is `side`. */
    group: string | null;
    /** Set on the field that is the status of what the screen saves: which of its values mean what. */
    status: { draft: string; pending: string; published: string } | null;
}

export interface ListRow {
    id: string;
    /** The text of each column, by the column's key. */
    cells: Record<string, string>;
    /** Not this person's to open: the row has no way into an edit screen. */
    locked?: boolean;
}

/** How a list is shown now: the search, the sort, the view and the page. */
export interface ListShown {
    s: string;
    view: string | null;
    /** What is chosen in the resource's filters, by filter key. */
    filters: Record<string, string>;
    orderby: string | null;
    order: 'asc' | 'desc' | null;
    page: number;
    pages: number;
    total: number;
}

export type SharedProps = { admin: AdminShared; errors: Record<string, string> };
