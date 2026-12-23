import type { CSSProperties } from 'react';
import { cx } from './button';
import { ICONS, type AdminIconName } from './icon-paths';

/** An icon by name, a base64 SVG data URI, or an address on this site that serves one. */
export type AdminIconSource = AdminIconName | `data:image/svg+xml;base64,${string}` | `/${string}`;

// A data URI is base64 and nothing else; an address may hold nothing that could close the CSS
// string or reach another site.
const DRAWN = /^(?:data:image\/svg\+xml;base64,[A-Za-z0-9+/]+={0,2}|\/(?!\/)[\w\-./?=&%]*)$/;

/**
 * A menu or screen icon in the current text colour. A data URI or an address is drawn as a mask
 * over that colour, so a package's SVG matches the menu around it, as WordPress tints them. The
 * stylesheet's `.cms-icon` holds the mask, so the page carries the image's address only once.
 */
export function AdminIcon({ icon, className }: { icon: AdminIconSource; className?: string }) {
    if (DRAWN.test(icon)) {
        return (
            <span
                className={cx('cms-icon', className)}
                aria-hidden="true"
                style={{ '--cms-icon': `url("${icon}")` } as CSSProperties}
            />
        );
    }
    // Only a name the list has of its own is an icon. Every object also has `constructor`, `toString` and
    // `__proto__`, and a plain lookup would take whatever those are for a shape.
    const { d, holes } = Object.prototype.hasOwnProperty.call(ICONS, icon) ? ICONS[icon as AdminIconName] : ICONS.admin;
    return (
        <svg
            className={className}
            viewBox="0 0 20 20"
            width="20"
            height="20"
            fill="currentColor"
            aria-hidden="true"
            focusable="false"
        >
            <path d={d} fillRule={holes ? 'evenodd' : undefined} />
        </svg>
    );
}
