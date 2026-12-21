import { Head, usePage } from '@inertiajs/react';
import type { SharedProps } from '../types';

export default function Dashboard() {
    const { name, user } = usePage<SharedProps>().props.admin;

    return (
        <div className="wrap">
            <Head title={`Dashboard · ${name}`} />
            <h1>Dashboard</h1>
            <div className="postbox">
                <h2 className="hndle">Welcome{user ? `, ${user.name}` : ''}</h2>
                <div className="inside">
                    <p>This is {name}. Screens that packages add appear in the menu on the left.</p>
                </div>
            </div>
        </div>
    );
}
