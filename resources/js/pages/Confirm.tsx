import { Head, useForm, usePage } from '@inertiajs/react';
import { FormField as Row, FormTable, SubmitButton } from '@otwdesign/admin-ui';
import type { FormEvent } from 'react';
import type { SharedProps } from '../types';

/** Asks for the person's own password before a screen that decides who may do what. */
export default function Confirm() {
    const { name, root } = usePage<SharedProps>().props.admin;
    const form = useForm({ password: '' });
    const error = form.errors.password;

    const submit = (event: FormEvent) => {
        event.preventDefault();
        form.post(`${root}/confirm`, { onFinish: () => form.reset('password') });
    };

    return (
        <div className="wrap">
            <Head title={`Confirm your password · ${name}`} />
            <h1>Confirm your password</h1>
            <p>
                Users and roles decide who may do what here, so they ask for your password again when you haven't
                typed it for a while. A change you were making was not saved: make it again afterwards.
            </p>
            <form onSubmit={submit} noValidate>
                <FormTable>
                    <Row htmlFor="confirm-password" label="Your password">
                        <input
                            id="confirm-password"
                            type="password"
                            name="password"
                            className="regular-text"
                            autoComplete="current-password"
                            autoFocus
                            required
                            aria-invalid={error ? true : undefined}
                            aria-describedby={error ? 'confirm-password-error' : undefined}
                            value={form.data.password}
                            onChange={(event) => form.setData('password', event.target.value)}
                        />
                        {error && (
                            <p className="field-error" id="confirm-password-error" role="alert">
                                {error}
                            </p>
                        )}
                    </Row>
                </FormTable>
                <SubmitButton disabled={form.processing}>Confirm</SubmitButton>
            </form>
        </div>
    );
}
