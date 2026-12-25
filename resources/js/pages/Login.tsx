import { Head, useForm, usePage } from '@inertiajs/react';
import type { FormEvent } from 'react';
import type { SharedProps } from '../types';

interface Props {
    /** Where someone goes who lost their password, when there is such a page. */
    lost: string | null;
    /** What is said once, above the form: that a new password was set. */
    said: string | null;
}

/** wp-login.php: a narrow column centred on grey. */
export default function Login({ lost, said }: Props) {
    const { name, root, logo } = usePage<SharedProps>().props.admin;
    const form = useForm({ email: '', password: '', remember: false });

    const submit = (event: FormEvent) => {
        event.preventDefault();
        form.post(`${root}/login`, { onFinish: () => form.reset('password') });
    };

    return (
        <main className="cms-login">
            <Head title={`Log In · ${name}`} />
            <div id="login">
                <h1 className="login-title">{logo ? <img className="login-logo" src={logo} alt={name} /> : name}</h1>
                {said && !form.errors.email && (
                    <div className="notice notice-success" role="status">
                        <p>{said}</p>
                    </div>
                )}
                {form.errors.email && (
                    <div className="notice notice-error" role="alert">
                        <p>{form.errors.email}</p>
                    </div>
                )}
                <form onSubmit={submit}>
                    <label htmlFor="user-login">Email Address</label>
                    <input
                        id="user-login"
                        type="email"
                        name="email"
                        className="input"
                        autoComplete="username"
                        required
                        autoFocus
                        value={form.data.email}
                        onChange={(event) => form.setData('email', event.target.value)}
                    />
                    <label htmlFor="user-pass">Password</label>
                    <input
                        id="user-pass"
                        type="password"
                        name="password"
                        className="input"
                        autoComplete="current-password"
                        required
                        value={form.data.password}
                        onChange={(event) => form.setData('password', event.target.value)}
                    />
                    <p className="login-remember">
                        <label>
                            <input
                                type="checkbox"
                                name="remember"
                                checked={form.data.remember}
                                onChange={(event) => form.setData('remember', event.target.checked)}
                            />{' '}
                            Remember Me
                        </label>
                    </p>
                    <p className="login-submit">
                        <button type="submit" className="button button-primary" disabled={form.processing}>
                            Log In
                        </button>
                    </p>
                </form>
                {lost && (
                    <p className="login-links">
                        <a href={lost}>Lost your password?</a>
                    </p>
                )}
                <p className="login-links">
                    <a href="/">← Go to the site</a>
                </p>
            </div>
        </main>
    );
}

// The sign-in page stands alone, outside the admin's frame.
Login.layout = (page: React.ReactNode) => page;
