import { Link, router, usePage } from '@inertiajs/react';
import { AdminIcon, cx, Notice, type AdminIconSource } from './kit';
import { useEffect, useRef, useState, type MouseEvent, type ReactNode, type SyntheticEvent } from 'react';
import { leaves } from './leaving';
import { signedOut } from './typed';
import type { MenuItem, SharedProps } from './types';

type MenuPreference = 'auto' | 'folded' | 'unfolded';

const MENU_KEY = 'admin.menu';
const AUTO_FOLD = '(max-width: 960px)';

function storedPreference(): MenuPreference {
    const value = window.localStorage.getItem(MENU_KEY);
    return value === 'folded' || value === 'unfolded' ? value : 'auto';
}

/** A noun as a heading or a button writes it: "media file" is "Media File". */
export const headed = (noun: string) => noun.replace(/(^| )\S/g, (letter) => letter.toUpperCase());

/** A menu item's address: the admin's root, then the item's path. */
function itemUrl(root: string, item: MenuItem): string {
    return item.path ? `${root}/${item.path}` : root;
}

/** The item the current page belongs to: the longest address the page's path starts with. */
function currentItem(root: string, menu: MenuItem[], url: string): MenuItem | undefined {
    // Once a place behind the `#` was gone to, the router has the site's name in it too.
    const path = new URL(url, window.location.href).pathname;
    return menu
        .filter((item) => {
            const address = itemUrl(root, item);
            return path === address || (item.path !== '' && path.startsWith(`${address}/`));
        })
        .sort((a, b) => b.path.length - a.path.length)[0];
}

/**
 * The UI kit links with plain anchors. A click on one that leads to another admin page becomes an
 * Inertia visit, so a list's sort and page links don't reload the whole page.
 */
function visitInside(root: string, event: MouseEvent<HTMLElement>) {
    const modified = event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey;
    if (event.defaultPrevented || modified) return;
    const anchor = (event.target as Element).closest('a');
    if (!anchor || anchor.target || anchor.hasAttribute('download')) return;
    if (anchor.getAttribute('href')?.startsWith('#')) return;
    const url = new URL(anchor.href, window.location.href);
    const inside = url.pathname === root || url.pathname.startsWith(`${root}/`);
    if (url.origin !== window.location.origin || !inside) return;

    event.preventDefault();
    router.visit(url.href);
}

/**
 * What the last action did, where WordPress shows its notices: under the screen's heading. `seen` says where on the
 * site the record it is about is found, on a screen that knows, and `noun` what one is called. `children` is what the
 * screen itself has to add.
 */
export function AdminNotice({ seen, noun, children }: { seen?(record: string): string | undefined; noun?: string; children?: ReactNode }) {
    const { notice } = usePage<SharedProps>().props.admin;
    const [over, setOver] = useState<typeof notice>();
    // What was said of the last save is no word on one that came to nothing since. The line for that is lost.tsx's.
    useEffect(() => {
        const ends = [router.on('httpException', () => setOver(notice)), router.on('networkError', () => setOver(notice))];

        return () => ends.forEach((end) => end());
    }, [notice]);
    if (!notice || notice === over) return null;
    const at = notice.record === undefined ? undefined : seen?.(notice.record);

    return (
        <Notice type={notice.kind} role={notice.kind === 'error' ? 'alert' : 'status'}>
            {notice.message}
            {at !== undefined && (
                <>
                    {' '}
                    <a href={at}>View {noun}</a>
                </>
            )}
            {children}
        </Notice>
    );
}

function AccountMenu({ name, root }: { name: string; root: string }) {
    const [open, setOpen] = useState(false);
    const item = useRef<HTMLLIElement>(null);

    useEffect(() => {
        if (!open) return;
        const close = (event: PointerEvent) => {
            if (!item.current?.contains(event.target as Node)) setOpen(false);
        };
        document.addEventListener('pointerdown', close);
        return () => document.removeEventListener('pointerdown', close);
    }, [open]);

    return (
        <li
            ref={item}
            id="wp-admin-bar-my-account"
            className={cx('menupop', open && 'hover')}
            onKeyDown={(event) => {
                if (event.key === 'Escape') setOpen(false);
            }}
        >
            <button
                type="button"
                className="ab-item"
                aria-expanded={open}
                aria-controls="wp-admin-bar-user-actions"
                onClick={() => setOpen(!open)}
            >
                <span className="ab-label">Howdy, {name}</span>
                <span className="avatar avatar-small" aria-hidden="true">
                    <AdminIcon icon="users" />
                </span>
            </button>
            <div className="ab-sub-wrapper" id="wp-admin-bar-user-actions">
                <ul className="ab-submenu">
                    <li id="wp-admin-bar-user-info">
                        <span className="avatar avatar-large" aria-hidden="true">
                            <AdminIcon icon="users" />
                        </span>
                        <span className="display-name">{name}</span>
                    </li>
                    <li id="wp-admin-bar-edit-profile">
                        <Link className="ab-item" href={`${root}/profile`} onClick={() => setOpen(false)}>
                            Edit Profile
                        </Link>
                    </li>
                    <li id="wp-admin-bar-logout">
                        <button
                            type="button"
                            className="ab-item"
                            onClick={() => leaves(() => router.post(`${root}/logout`, {}, { onFinish: signedOut }))}
                        >
                            Log Out
                        </button>
                    </li>
                </ul>
            </div>
        </li>
    );
}

/** What flies out of a menu item moves up by what would be below the window, and never under the bar, as in WordPress. */
function keepInWindow({ currentTarget }: SyntheticEvent<HTMLElement>) {
    const flyout = currentTarget.querySelector<HTMLElement>('.wp-submenu')!;
    flyout.style.top = '';
    const { top, bottom } = flyout.getBoundingClientRect();
    const below = Math.min(bottom - window.innerHeight, top - 32);
    // Where the items stand in the menu itself, `top` says nothing: on a phone, and once their section is open.
    if (below > 0) flyout.style.top = `${flyout.offsetTop - below}px`;
}

/** WordPress's admin frame: the bar on top, the menu on the left, the screen, and the footer. */
export function AdminLayout({ children }: { children: ReactNode }) {
    const { props, url } = usePage<SharedProps>();
    const { name, root, menu, user, footer } = props.admin;
    const [preference, setPreference] = useState<MenuPreference>(storedPreference);
    const [menuOpen, setMenuOpen] = useState(false);

    // A guest, or a user who may not enter, gets the page alone.
    if (!user) return children;

    const current = currentItem(root, menu, url);
    const toggleFolded = () => {
        const narrow = window.matchMedia(AUTO_FOLD).matches;
        const folded: MenuPreference = narrow ? 'unfolded' : 'folded';
        const next: MenuPreference = preference === folded ? 'auto' : folded;
        setPreference(next);
        if (next === 'auto') window.localStorage.removeItem(MENU_KEY);
        else window.localStorage.setItem(MENU_KEY, next);
    };

    return (
        <div
            className={cx(
                'cms-admin',
                preference !== 'unfolded' && 'auto-fold',
                preference === 'folded' && 'folded',
                menuOpen && 'wp-responsive-open',
            )}
            onKeyDown={(event) => {
                if (event.key === 'Escape' && menuOpen) setMenuOpen(false);
            }}
        >
            <a className="screen-reader-shortcut" href="#wpbody-content">
                Skip to main content
            </a>
            <header id="wpadminbar">
                <div className="quicklinks">
                    <ul className="ab-top-menu">
                        <li id="wp-admin-bar-menu-toggle">
                            <button
                                type="button"
                                className="ab-item menu-toggle"
                                aria-expanded={menuOpen}
                                aria-controls="adminmenumain"
                                onClick={() => setMenuOpen(!menuOpen)}
                            >
                                <svg viewBox="0 0 20 20" width="20" height="20" aria-hidden="true" focusable="false">
                                    <path d="M2 4h16v2.2H2zM2 8.9h16v2.2H2zM2 13.8h16V16H2z" fill="currentColor" />
                                </svg>
                                <span className="screen-reader-text">Menu</span>
                            </button>
                        </li>
                        <li id="wp-admin-bar-site-name">
                            <a className="ab-item" href="/">
                                <svg viewBox="0 0 20 20" width="20" height="20" aria-hidden="true" focusable="false">
                                    <path
                                        d="M10 2 1.5 9.6l1.3 1.4L4 10v8h4.5v-5h3v5H16v-8l1.2 1 1.3-1.4Z"
                                        fill="currentColor"
                                    />
                                </svg>
                                <span className="ab-label">{name}</span>
                                <span className="screen-reader-text"> (view site)</span>
                            </a>
                        </li>
                    </ul>
                    <ul className="ab-top-menu ab-top-secondary">
                        <AccountMenu name={user.name} root={root} />
                    </ul>
                </div>
            </header>
            <div id="adminmenumain">
                <div id="adminmenuback" />
                <div id="adminmenuwrap">
                    <nav aria-label="Main menu">
                        <ul id="adminmenu">
                            {menu.filter((item) => item.under === undefined).map((item, index) => {
                                const inside = menu.filter((sub) => sub.under === item.path);
                                const isCurrent = current !== undefined && (current.under ?? current.path) === item.path;
                                return (
                                    <li
                                        key={item.path}
                                        className={cx(
                                            'menu-top',
                                            index === 1 && 'menu-top-separated',
                                            inside.length > 0 && 'wp-has-submenu',
                                            isCurrent ? 'wp-has-current-submenu wp-menu-open' : 'wp-not-current-submenu',
                                        )}
                                        onMouseEnter={keepInWindow}
                                        onFocus={keepInWindow}
                                    >
                                        <Link
                                            href={itemUrl(root, item)}
                                            className="menu-top"
                                            aria-current={isCurrent && inside.length === 0 ? 'page' : undefined}
                                            onClick={() => setMenuOpen(false)}
                                        >
                                            <span className="wp-menu-image">
                                                <AdminIcon icon={item.icon as AdminIconSource} />
                                            </span>
                                            <span className="wp-menu-name">{item.label}</span>
                                        </Link>
                                        <ul className="wp-submenu" aria-label={item.label}>
                                            <li className="wp-submenu-head" aria-hidden="true">
                                                {item.label}
                                            </li>
                                            {inside.map((sub) => (
                                                <li key={sub.path} className={sub.path === current?.path ? 'current' : undefined}>
                                                    <Link
                                                        href={itemUrl(root, sub)}
                                                        aria-current={sub.path === current?.path ? 'page' : undefined}
                                                        onClick={() => setMenuOpen(false)}
                                                    >
                                                        {sub.label}
                                                    </Link>
                                                </li>
                                            ))}
                                        </ul>
                                    </li>
                                );
                            })}
                            <li id="collapse-menu">
                                <button type="button" id="collapse-button" onClick={toggleFolded}>
                                    <span className="collapse-button-icon" aria-hidden="true">
                                        <svg viewBox="0 0 20 20" width="20" height="20" focusable="false">
                                            <path
                                                d="M10 1.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17Zm1.6 4.4L7.5 10l4.1 4.1-1.4 1.4L4.7 10l5.5-5.5Z"
                                                fill="currentColor"
                                            />
                                        </svg>
                                    </span>
                                    <span className="collapse-button-label">Collapse Menu</span>
                                </button>
                            </li>
                        </ul>
                    </nav>
                </div>
            </div>
            <div id="wpcontent">
                <main id="wpbody-content" tabIndex={-1} onClick={(event) => visitInside(root, event)}>
                    {children}
                </main>
            </div>
            <footer id="wpfooter">
                {footer !== '' && <p id="footer-left">{footer ?? `Thank you for creating with ${name}.`}</p>}
            </footer>
        </div>
    );
}
