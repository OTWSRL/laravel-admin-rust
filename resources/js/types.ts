/** One item of the admin's menu, as the server shares it. */
export interface MenuItem {
    label: string;
    /** The path inside the admin; the empty path is the dashboard. */
    path: string;
    /** The path of the item this one stands under. A top item has none. */
    under?: string;
    /** A top item's icon. One under another has none. */
    icon?: string;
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
    notice: { kind: 'success' | 'error'; message: string; record?: string } | null;
}

/** What is done to the ticked records of a list, or to the one a form shows. */
export interface Action {
    key: string;
    label: string;
    confirm: string | null;
    row: boolean;
    plain?: boolean;
    /** The address of the page that asks for more, where there is one. It does it then, and nothing is asked before. */
    page?: string;
}

/** The page that `action` leads to, for the records `ids`. */
export const pageOf = ({ page }: Action, ids: string[]) => page && `${page}?ids=${ids.map(encodeURIComponent).join(',')}`;

/** A column of a resource's list. */
export interface ListColumn {
    key: string;
    label: string;
    sortable: boolean;
    /** The first click on its header puts the highest first. */
    highest_first?: boolean;
    /** The list stands by it before anybody sorts it, the way round that its first click gives. */
    opens_sorted?: boolean;
    numeric: boolean;
}

/** A resource's list, as its screen receives it. */
export interface ListResource {
    slug: string;
    label: string;
    /** What one row and several rows are called. */
    noun: [string, string];
    columns: ListColumn[];
    searchable: boolean;
    bulk_actions: Action[];
    /** Whether the list has an "Add" button and each row an edit screen. */
    creatable: boolean;
    editable: boolean;
    /** Whether a row that has no edit screen leads to a page that shows it. */
    viewable?: boolean;
    /** Whether each bulk action takes the person's password. */
    password?: boolean;
    /** The ways of narrowing the list, shown as links above it. */
    views: { key: string; label: string; count: number | null }[];
    /** The drop-downs that narrow the list: what each shows while nothing is chosen, and its choices. */
    filters: { key: string; label: string; options: [string, string][] }[];
    /** Whether the list can be shown as a grid of tiles. */
    grid?: boolean;
    /** Whether records are added by uploading files. */
    uploads?: boolean;
    /** Where a row's record is seen on the site, with `{slug}` for what the row says. */
    site?: string;
}

/** A file a record stands for: what a tile shows and a chooser hands back. */
export interface Attachment {
    url: string;
    name: string;
    title: string;
    mime: string;
    alt: string;
    picture: boolean;
    width: number | null;
    height: number | null;
    sizes: { name: string; label: string; url: string; width: number; height: number }[];
}

/** What a resource's upload screen takes. */
export interface Uploads {
    max_bytes: number;
    accept: string[];
}

/** The admin's library of files, as a form may use it. */
export interface Library {
    /** Where the chooser and the attachment field's own drawing are fetched from. */
    src: string;
    /** The library's address inside the admin, when this person may choose from it. */
    pick?: string;
    /** What the library takes, when this person may add to it. */
    uploads?: Uploads;
}

/** One field of a resource's add and edit screens. */
export interface FormField {
    key: string;
    label: string;
    type: 'text' | 'email' | 'password' | 'textarea' | 'select' | 'lookup' | 'checkbox' | 'datetime' | 'number' | 'color' | 'richtext' | 'attachment' | 'checklist' | 'tags' | 'box';
    /**
     * A select's choices, as value and label. A lookup's are one page of many: its search box asks for another. What
     * a list of tick boxes and a box of tags are told is for the file that draws them (fields.ts), and a number's
     * range for digits.ts.
     */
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
    /** The file an attachment field shows. What else it is told is for the file that draws it (media.ts). */
    attachment?: Attachment;
    /** For which choices it shows, when it doesn't always. */
    when?: When;
    /** The time zone a date and a time are typed in. */
    zone?: string;
    /** Where a package's box is fetched from, its fields and what they hold. What else it is told is for that file (box.ts). */
    src?: string;
    fields?: FormField[];
    first?: Record<string, string>;
}

/** For which choices a field shows: see `When` in settings.rs. */
export type When = { is: [string, string] } | { all: When[] } | { any: When[] };

/** What there is beside a record: its earlier versions, and what is kept of its form while somebody types in it. */
export interface Kept {
    /** The keys of the fields whose words are kept. None when they aren't. */
    keeps: string[];
    /** How many earlier versions there are, when there are any. */
    revisions?: number;
    /** The mark of this person's own autosave, when it is newer than the record. */
    autosave?: string;
    /** Set when what there is could not be read. */
    unread?: boolean;
}

/** Where the record of a form is seen on the site. */
export interface OnSite {
    /** Where a visitor finds it now, when they do. */
    at?: string;
    /** Whether the site's page can be looked at with what the form holds in it. */
    previews?: boolean;
}

/** The form that adds a record. */
export interface NewRecord {
    fields: FormField[];
    /** Each field's value. A password's is always empty. */
    values: Record<string, string>;
    /** Where the tree of tick boxes and the box of tags are fetched from, when the form has either. */
    boxes?: string;
}

export interface ListRow {
    id: string;
    /** The text of each column, by the column's key. */
    cells: Record<string, string>;
    /** Not this person's to change: the row has no way into an edit screen, no action and no box. */
    locked?: boolean;
    /** The row has no way into a screen of its own, and may have actions. */
    closed?: boolean;
    /** The keys of the actions that are not offered under this row. */
    without?: string[];
    /** How many steps below the top it stands: under the last row before it that is one step higher. */
    level?: number;
    /** A row of an earlier page, shown once more above what is under it: it says where one is, and nothing is done to it. */
    again?: boolean;
    /** The file the row stands for. */
    file?: Attachment;
    /** What stands for `{slug}` in the address a visitor finds the record at, when they find it. */
    at?: string;
    /** Whether it has a preview, which no visitor finds. */
    preview?: boolean;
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
    /** How a list that has a grid is shown now. */
    mode?: 'grid' | 'list';
}

export type SharedProps = {
    admin: AdminShared;
    errors: Record<string, string>;
    /** For how many seconds a password counts that the page shows more for. See `typed.ts`. */
    typed?: number;
};
