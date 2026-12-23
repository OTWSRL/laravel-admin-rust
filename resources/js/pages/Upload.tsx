import { Head, usePage } from '@inertiajs/react';
import { Block } from '../kit';
import { AdminNotice } from '../layout';
import type { SharedProps, Uploads } from '../types';

interface Props {
    resource: { slug: string; label: string; noun: [string, string] };
    uploads: Uploads;
    /** Where the upload screen's own file is fetched from. */
    blocks: string;
    /** Whether this person may see the list the files go to, and open what they add. */
    lists: boolean;
    edits: boolean;
}

/** The screen that adds records by uploading files, as WordPress's "Upload New Media". */
export default function Upload({ resource, uploads, blocks, lists, edits }: Props) {
    const { name, root } = usePage<SharedProps>().props.admin;
    const base = `${root}/${resource.slug}`;

    return (
        <div className="wrap">
            <Head title={`Upload New ${resource.label} · ${name}`} />
            <h1 className="wp-heading-inline">Upload New {resource.label}</h1>
            {lists && (
                <a className="page-title-action" href={base}>
                    All {resource.label}
                </a>
            )}
            <hr className="wp-header-end" />
            <AdminNotice />
            <Block src={blocks} draw="uploader" options={{ url: `${base}/upload`, uploads, base, edits }} />
        </div>
    );
}
