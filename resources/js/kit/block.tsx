import { useEffect, useRef } from 'react';

/**
 * A building block that is a file of its own (the grid of a list, the upload screen, an attachment field): fetched
 * from `src` by the screens that show one, and by no other. The file draws into the element it is handed. Give the
 * block a `key` made of what it shows, so that it is drawn again when that changes.
 */
export function Block<Options>({ src, draw, options }: { src: string; draw: string; options: Options }) {
    const host = useRef<HTMLDivElement>(null);
    // The block is started once and keeps calling: what it calls is always the page as it is now.
    const latest = useRef(options);
    latest.current = options;

    useEffect(() => {
        let gone = false;
        let drawn: { destroy(): void } | undefined;
        (import(/* @vite-ignore */ src) as Promise<Record<string, (host: HTMLElement, options: Options) => { destroy(): void }>>)
            .then((file) => {
                if (!gone && host.current) drawn = file[draw]?.(host.current, latest.current);
            })
            // Without the file the screen stands as it is, with the block's place empty.
            .catch(() => undefined);

        return () => {
            gone = true;
            drawn?.destroy();
        };
    }, [src, draw]);

    return <div ref={host} />;
}
