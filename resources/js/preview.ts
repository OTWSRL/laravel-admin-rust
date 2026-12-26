import { useRef, useState } from 'react';
import type { Said } from './autosave';

const BLOCKED = 'Your browser did not open a tab for the preview. Allow this site to open one, and press the button again.';
const NOT_KEPT = 'There is no preview: what you typed could not be kept.';
const NOTHING = 'There is nothing to preview yet. Write something first.';

/** Some names as a sentence says them: "Categories, Tags and Picture". */
function named(names: string[]): string {
    return names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;
}

/**
 * Opens the site's own page of the record a form holds, in a tab of its own, with the words of the form in it. They
 * are kept first, and where they can't be, no page is shown: it would be the one from before.
 */
export function usePreview({
    base,
    id,
    now,
    empty,
    stale,
}: {
    /** The resource's address in the admin. */
    base: string;
    id: string | null;
    /** Keeps the form's words, and answers where they are then: see `useAutosave`. */
    now(): Promise<{ id: string; mark: string | null } | null>;
    /** Whether the form is a new one with no word in it. */
    empty(): boolean;
    /** What the fields are called that were changed and that a preview shows as they were last saved. */
    stale(): string[];
}) {
    const [told, setTold] = useState<Said | null>(null);
    const [busy, setBusy] = useState(false);
    // One tab for one form, however often it is previewed, and none shared by two.
    const name = useRef(`preview-${base}-${id ?? Math.random().toString(36).slice(2)}`);
    const last = useRef<Window | null>(null);

    const open = async () => {
        if (busy) return;
        if (empty()) return setTold({ text: NOTHING, wrong: true });
        // A browser opens a tab while a click lasts, and not once an answer has come.
        const tab = window.open('about:blank', name.current);
        if (!tab) return setTold({ text: BLOCKED, wrong: true });
        // Safari finds no tab by its name once that has lost its hold on this page, and opens another.
        if (last.current !== tab) last.current?.close();
        last.current = tab;
        // The site's page has no hold on the form it is a preview of.
        tab.opener = null;
        setBusy(true);
        const kept = await now().catch(() => null);
        setBusy(false);
        if (!kept) {
            tab.close();
            return setTold({ text: NOT_KEPT, wrong: true });
        }
        const typed = kept.mark === null ? '' : `/${encodeURIComponent(kept.mark)}`;
        tab.location.replace(`${base}/${encodeURIComponent(kept.id)}/preview${typed}`);
        tab.focus();
        const others = stale();
        setTold(others.length === 0 ? null : { text: `The preview shows ${named(others)} as last saved.`, wrong: false });
    };

    return { told, busy, open };
}
