import { Head, Link, router, usePage } from '@inertiajs/react';
import { signedOut } from '../typed';
import type { SharedProps } from '../types';

interface Props {
    error: { status: number; message: string };
}

const TITLES: Record<number, string> = {
    403: 'Sorry, you are not allowed to access this page.',
    404: "This admin page doesn't exist.",
    429: 'Too much was asked at once. Try again in a moment.',
};

/** WordPress's wp_die() box. Inside the admin's frame it sits where the screen would. */
export default function Error({ error }: Props) {
    const { name, root, user } = usePage<SharedProps>().props.admin;
    const title = Object.prototype.hasOwnProperty.call(TITLES, error.status) ? TITLES[error.status] : 'Something went wrong.';
    // What can't be had for a while says why, and what to do. Without words of its own it is only the status's name.
    const says = error.status === 503 && error.message !== 'Service Unavailable';
    const box = (
        <div className="cms-die">
            <Head title={`${error.status} · ${name}`} />
            <h1>{title}</h1>
            {says ? (
                <p>{error.message}</p>
            ) : (
                error.status >= 500 && (
                    <p>If you were saving or deleting something, look whether that was done before you send it again.</p>
                )
            )}
            {error.status === 429 && <p>If you were saving or deleting something, nothing of it was changed.</p>}
            {error.status === 403 && !user ? (
                <p>
                    Ask an administrator for access, or{' '}
                    <button type="button" className="button-link" onClick={() => router.post(`${root}/logout`, {}, { onFinish: signedOut })}>
                        log out
                    </button>{' '}
                    and sign in as someone else.
                </p>
            ) : (
                <p>
                    <Link href={root}>Go to the Dashboard</Link>
                </p>
            )}
        </div>
    );

    return user ? box : <main className="cms-login">{box}</main>;
}
