import { Head, useForm, usePage } from '@inertiajs/react';
import type { FormEvent } from 'react';
import { BrandIcon, brandStyle } from '../brand';
import type { SharedProps } from '../types';

/** wp-login.php: a narrow column centred on grey. */
export default function Login() {
    const admin = usePage<SharedProps>().props.admin;
    const { name, root, logo } = admin;
    const form = useForm({ email: '', password: '', remember: false });

    const submit = (event: FormEvent) => {
        event.preventDefault();
        form.post(`${root}/login`, { onFinish: () => form.reset('password') });
    };

    return (
        <main className="cms-login" style={brandStyle(admin)}>
            <Head title={`Log In · ${name}`} />
            <BrandIcon admin={admin} />
            <div id="login">
                <h1 className="login-title">{logo ? <img className="login-logo" src={logo} alt={name} /> : name}</h1>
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
                <p className="login-links">
                    <a href="/">← Go to the site</a>
                </p>
            </div>
        </main>
    );
}

// The sign-in page stands alone, outside the admin's frame.
Login.layout = (page: React.ReactNode) => page;
