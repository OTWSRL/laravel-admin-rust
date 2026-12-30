import { Head, usePage } from '@inertiajs/react';
import { Block } from '../kit';
import { AdminNotice } from '../layout';
import type { SharedProps } from '../types';

interface Props {
    /** The boxes that packages have for this person: the file that draws them, and where it asks for them. */
    boxes?: { src: string };
}

export default function Dashboard({ boxes }: Props) {
    const { name, user } = usePage<SharedProps>().props.admin;

    return (
        <div className="wrap">
            <Head title={`Dashboard · ${name}`} />
            <h1>Dashboard</h1>
            <AdminNotice />
            <div className="postbox">
                <h2 className="hndle">Welcome{user ? `, ${user.name}` : ''}</h2>
                <div className="inside">
                    <p>This is {name}. Screens that packages add appear in the menu on the left.</p>
                </div>
            </div>
            {boxes && <Block src={boxes.src} draw="boxes" options={boxes} />}
        </div>
    );
}
