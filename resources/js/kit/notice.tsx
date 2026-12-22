import type { ReactNode } from 'react';
import { cx } from './button';
import { DismissButton } from './dismiss-button';

/** A notice's colour: blue, green, yellow or red, as WordPress's `notice-*` classes. */
type NoticeType = 'info' | 'success' | 'warning' | 'error';

/**
 * A notice, as printed on `admin_notices`. Text children are wrapped in a paragraph; pass
 * elements to lay out more.
 */
export function Notice({
    type = 'info',
    title,
    role,
    inline = false,
    dismissible = false,
    children,
}: {
    type?: NoticeType;
    title?: ReactNode;
    /** `status` or `alert` when the notice reports what just happened. */
    role?: 'status' | 'alert';
    /** Inside a box or form rather than at the top of the screen. */
    inline?: boolean;
    /** Adds the × that hides it (`is-dismissible`). */
    dismissible?: boolean;
    children?: ReactNode;
}) {
    return (
        <div
            className={cx('notice', `notice-${type}`, inline && 'inline', dismissible && 'is-dismissible')}
            role={role}
        >
            {title && (
                <p>
                    <strong>{title}</strong>
                </p>
            )}
            {typeof children === 'string' ? <p>{children}</p> : children}
            {dismissible && <DismissButton />}
        </div>
    );
}
