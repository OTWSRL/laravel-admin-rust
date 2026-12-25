import type { ReactNode } from 'react';
import { FormField } from './forms';

/** The key of a form's problem with the person's own password: `OWN_PASSWORD` in settings.rs. */
export const PASSWORD = '_password';

/** A password as the server reads one: a JSON string, quotes included, since it trims every other string. */
export const asTyped = (password: string) => password && JSON.stringify(password);

/** The box for the person's own password, and what is wrong with what was typed into it. */
export function PasswordBox({
    id,
    value,
    problem,
    autoFocus,
    onChange,
}: {
    id: string;
    value: string;
    problem: string | undefined;
    autoFocus?: boolean;
    onChange(value: string): void;
}) {
    return (
        <>
            <input
                id={id}
                type="password"
                className="regular-text"
                autoComplete="current-password"
                autoFocus={autoFocus}
                aria-invalid={problem ? true : undefined}
                aria-describedby={problem ? `${id}-error` : undefined}
                value={value}
                onChange={(event) => onChange(event.target.value)}
            />
            {problem && (
                <p className="field-error" id={`${id}-error`} role="alert">
                    {problem}
                </p>
            )}
        </>
    );
}

/** The same as a row of a form table, for a form that takes the password with every save. */
export function PasswordRow({ id, children }: { id: string; children: ReactNode }) {
    return (
        <FormField
            htmlFor={id}
            label={
                <>
                    Your password<span className="description"> (required)</span>
                </>
            }
            description="Asked for with each change here."
        >
            {children}
        </FormField>
    );
}
