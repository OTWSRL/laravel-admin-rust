import { Head } from '@inertiajs/react';
import type { CSSProperties } from 'react';
import type { AdminShared } from './types';

// The server takes a colour only in this form. It is read here again because here is where it
// becomes part of a style.
const COLOR = /^#[0-9a-f]{6}$/i;

/** `#rrggbb` as the three numbers the stylesheet makes its see-through colours from. */
function channels(color: string): string {
    return [1, 3, 5].map((at) => parseInt(color.slice(at, at + 2), 16)).join(' ');
}

/**
 * The site's own colour, for the element that carries the stylesheet's colours. The darker and
 * lighter shades the stylesheet names are mixed from it.
 */
export function brandStyle(admin: AdminShared): CSSProperties | undefined {
    const color = admin.color;
    if (!color || !COLOR.test(color)) return undefined;
    const mixed = (share: number, into: string) => `color-mix(in srgb, ${color} ${share}%, ${into})`;

    return {
        '--wp-highlight': color,
        '--wp-highlight-rgb': channels(color),
        '--wp-highlight-10': mixed(90, '#000'),
        '--wp-highlight-20': mixed(80, '#000'),
        '--wp-link-hover': mixed(80, '#000'),
        '--wp-submenu-focus': mixed(65, '#fff'),
    } as CSSProperties;
}

/** The browser tab's icon, when the site names one. */
export function BrandIcon({ admin }: { admin: AdminShared }) {
    if (!admin.icon) return null;

    return (
        <Head>
            <link head-key="icon" rel="icon" href={admin.icon} />
        </Head>
    );
}
