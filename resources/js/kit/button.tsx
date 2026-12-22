import type { ButtonHTMLAttributes } from 'react';

/** WordPress's button styles: `button-primary`, `button` and the link-styled `button-link`. */
type ButtonVariant = 'primary' | 'secondary' | 'link' | 'delete';

/** Joins class names, skipping the falsy ones: `cx('button', small && 'button-small')`. */
export function cx(...names: (string | false | null | undefined)[]): string {
    return names.filter(Boolean).join(' ');
}

/** The class names for a button variant. */
function buttonClass(variant: ButtonVariant = 'secondary', small = false): string {
    return cx(
        variant === 'primary' && 'button button-primary',
        variant === 'secondary' && 'button',
        variant === 'link' && 'button-link',
        variant === 'delete' && 'button-link button-link-delete',
        small && 'button-small',
    );
}

interface Styled {
    variant?: ButtonVariant;
    small?: boolean;
}

/** A `<button>` in WordPress's styles. Defaults to `type="button"`, so it never submits by accident. */
export function Button({
    variant,
    small,
    className,
    type = 'button',
    ...rest
}: Styled & ButtonHTMLAttributes<HTMLButtonElement>) {
    return <button type={type} className={cx(buttonClass(variant, small), className)} {...rest} />;
}
