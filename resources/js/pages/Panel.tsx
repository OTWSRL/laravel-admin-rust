import { Head, router, usePage } from '@inertiajs/react';
import { Block } from '../kit';
import { AdminLayout, AdminNotice } from '../layout';
import { keepsWords } from '../leaving';
import { signedOut } from '../typed';
import type { SharedProps } from '../types';

interface Props {
    /** The file that draws the page, and which of its drawings this is. */
    src: string;
    draw: string;
    title: string;
    /** Whether it stands alone, outside the admin's frame, as the sign-in page does. */
    alone?: boolean;
    /** What the drawing is told. */
    options: object;
}

/** A page whose content is drawn from data by a file of its own: a package's settings, or the page that asks for a code. */
export default function Panel({ src, draw, title, alone, options }: Props) {
    const { props, url } = usePage<SharedProps>();
    const { admin, errors } = props;
    const { name, logo, root } = admin;
    const send = (method: 'post' | 'put', url: string, data: Record<string, string>, onFinish: () => void) =>
        router[method](url, data, {
            preserveScroll: true,
            onFinish: () => {
                if (url === `${root}/logout`) signedOut();
                onFinish();
            },
        });
    // Cards are drawn anew when they change. A form keeps what was typed into it, and is told.
    const panel = <Block key={draw === 'sections' ? JSON.stringify(options) : undefined} src={src} draw={draw} options={{ name, logo, root, title, errors, send, url, keepsWords, ...options }} />;
    const head = <Head title={`${title} · ${name}`} />;
    if (alone)
        return (
            <>
                {head}
                {panel}
            </>
        );

    return (
        <div className="wrap">
            {head}
            <h1>{title}</h1>
            <AdminNotice />
            {panel}
        </div>
    );
}

Panel.layout = ({ alone }: Props) => (alone ? [] : [AdminLayout]);
