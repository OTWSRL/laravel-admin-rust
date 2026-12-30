import type { FormField } from './types';

/**
 * How the box of a field for a number differs from one for a text. It is a text all the same: a box of the type
 * `number` is empty to a script that asks it for what it can't read ("1,000" in Firefox, "abc" in every browser), so
 * that would be saved as nothing and nobody told, and in Chromium the wheel changes the number. Here what was typed
 * reaches the server, which says what is wrong with it.
 */
export function digits({ type, options }: FormField): { width: string; keys: 'numeric' | 'text' } | undefined {
    if (type !== 'number') return undefined;
    const { smallest, largest } = options as unknown as { smallest: number; largest: number };

    return {
        // As narrow as WordPress's, while the longest of them fits.
        width: smallest > -1e5 && largest < 1e6 ? 'small-text' : 'regular-text',
        // The number pad of a phone may have no minus.
        keys: smallest < 0 ? 'text' : 'numeric',
    };
}
