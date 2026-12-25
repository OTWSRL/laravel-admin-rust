import type { When } from './types';

/** Whether a field with the condition `when` shows, beside the fields that do: what each of those holds, by key. */
export function holds(when: When | undefined, showing: Map<string, string>): boolean {
    if (!when) return true;
    if ('is' in when) return showing.get(when.is[0]) === when.is[1];
    if ('all' in when) return when.all.every((one) => holds(one, showing));

    return when.any.some((one) => holds(one, showing));
}
