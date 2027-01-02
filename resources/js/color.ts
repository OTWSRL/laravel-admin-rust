/** What the browser's picker stands on where there is no colour, which it can't say: one that nobody means to pick. */
const NONE = '#7f7f7f';

/** What stands beside the box of a field for a colour: the picker's own value, and whether what was typed is a colour. */
export function picked(typed: string): { value: string; isNone: boolean } {
    const color = /^#[0-9a-f]{6}$/i.exec(typed.trim())?.[0].toLowerCase();

    return { value: color ?? NONE, isNone: !color };
}
