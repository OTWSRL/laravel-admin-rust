import { useEffect, useRef } from 'react';
import { ICONS } from './icon-paths';

interface Drawing<Options> {
    update?(options: Options): void;
    destroy(): void;
}

/**
 * A building block that is a file of its own (the grid of a list, the upload screen, an attachment field): fetched
 * from `src` by the screens that show one, and by no other. The file draws into the element it is handed. Give the
 * block a `key` made of what it shows, so that it is drawn again when that changes. A file whose drawing has an
 * `update` is told of a change instead, and keeps what was typed into it. The admin's icons go with it: they are in the
 * page's script, and no file has them a second time.
 */
export function Block<Options>({ src, draw, options }: { src: string; draw: string; options: Options }) {
    const host = useRef<HTMLDivElement>(null);
    // The block is started once and keeps calling: what it calls is always the page as it is now.
    const latest = useRef(options);
    latest.current = options;

    const drawing = useRef<Drawing<Options> | undefined>(undefined);

    useEffect(() => {
        let gone = false;
        (import(/* @vite-ignore */ src) as Promise<Record<string, (host: HTMLElement, options: Options, icons: typeof ICONS) => Drawing<Options>>>)
            .then((file) => {
                if (!gone && host.current) drawing.current = file[draw]?.(host.current, latest.current, ICONS);
            })
            // Without the file the screen stands as it is, with the block's place empty.
            .catch(() => undefined);

        return () => {
            gone = true;
            drawing.current?.destroy();
            drawing.current = undefined;
        };
    }, [src, draw]);
    useEffect(() => drawing.current?.update?.(options), [options]);

    return <div ref={host} />;
}
