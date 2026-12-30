import type { FormField, When } from './types';

type Values = Record<string, string>;

/** A form as it was drawn: its fields, and what the record held. */
export interface Drawn {
    fields: FormField[];
    values: Values;
}

/** A form with one person's words in it, once somebody else has saved its record. */
export interface Merged {
    values: Values;
    /** The keys of the fields that hold what this person left in them. */
    mine: string[];
    /** The keys of those of them that the other one changed as well. */
    both: string[];
    /** The labels of those that can't take any more what this person typed or chose. */
    lost: string[];
}

const held = (values: Values, key: string) => (Object.prototype.hasOwnProperty.call(values, key) ? values[key]! : '');
const parts = (list: string) => list.split(',').filter(Boolean);

/** What a package's box holds, with what somebody typed into it, or `''` when that is what it holds anyway. */
function inBox({ fields = [], first = {} }: FormField, typed: string): string | undefined {
    const mine = JSON.parse(typed) as Values;
    if (Object.keys(mine).some((key) => !fields.some((field) => field.key === key))) return undefined;
    const all = { ...first, ...mine };

    return fields.every(({ key }) => held(all, key) === held(first, key)) ? '' : JSON.stringify(all);
}

/** What `field` holds of `typed`, or nothing at all when it can't hold that. */
function taking(field: FormField, was: FormField | undefined, typed: string, stored: string): string | undefined {
    if (!was) return stored;
    if (field.disabled || field.type !== was.type) return undefined;
    if (field.type === 'box') return typed && inBox(field, typed);
    const isOffered = (choice: string) => field.options?.some(([value]) => value === choice);
    // A choice that isn't there any more is no box that could be ticked off again.
    if (field.type === 'checklist') return parts(typed).filter(isOffered).join();

    return field.type !== 'select' || typed === '' || typed === stored || isOffered(typed) ? typed : undefined;
}

/** The fields that a condition asks. */
const asked = (when: When): string[] => ('is' in when ? [when.is[0]] : ('all' in when ? when.all : when.any).flatMap(asked));

/**
 * Which fields stand and fall together: those in one box at the side, as a status and its date, and a field with the one
 * whose choice it shows for. A half of each person's would be something that nobody meant.
 */
function together(fields: FormField[]): Map<string, string> {
    const of = new Map(fields.map((field) => [field.key, field.place === 'side' && field.group ? `side ${field.group}` : field.key]));
    for (const field of fields) {
        for (const key of field.when ? asked(field.when) : []) {
            const [one, other] = [of.get(field.key)!, of.get(key)];
            for (const [name, group] of of) if (group === other) of.set(name, one);
        }
    }

    return of;
}

/**
 * Puts what somebody typed into the form of the record as it is `now`. `was` is the form they typed it into. A field they
 * left alone holds what is stored now, whoever changed it, and one they changed holds theirs. `before` are the fields that both
 * had changed by then: they go on being asked about until one of the two gives way.
 */
export function merge(was: Drawn, now: Drawn, typed: Values, before: string[]): Merged {
    const old = new Map(was.fields.map((field) => [field.key, field]));
    /** The value is compared as a set where its order says nothing. */
    const same = (field: FormField, one: string, other: string) =>
        field.type === 'checklist' ? parts(one).sort().join() === parts(other).sort().join() : one === other;
    // A box says nothing for as long as nobody has changed it. A password is typed again each time.
    const isMine = (field: FormField | undefined) =>
        field !== undefined &&
        !field.disabled &&
        field.type !== 'password' &&
        !same(field, held(typed, field.key), field.type === 'box' ? '' : held(was.values, field.key));
    const isTheirs = (field: FormField) =>
        field.type === 'box'
            ? JSON.stringify(field.first) !== JSON.stringify(old.get(field.key)?.first)
            : !same(field, held(now.values, field.key), held(was.values, field.key));

    const values = { ...now.values };
    const own: string[] = [];
    const both: string[] = [];
    const lost = was.fields.filter((field) => isMine(field) && !now.fields.some(({ key }) => key === field.key));
    const groups = together(now.fields);
    for (const group of new Set(groups.values())) {
        const fields = now.fields.filter(({ key }) => groups.get(key) === group);
        const mine = fields.filter(({ key }) => isMine(old.get(key)));
        if (mine.length === 0) continue;
        // One that nobody could change here, before or now, is no part of what somebody chose.
        const open = fields.filter((field) => !(field.disabled && old.get(field.key)?.disabled !== false));
        const taken = open.map((field) => taking(field, old.get(field.key), held(typed, field.key), held(now.values, field.key)));
        if (taken.includes(undefined)) {
            lost.push(...mine);
            continue;
        }
        open.forEach((field, index) => {
            own.push(field.key);
            const value = (values[field.key] = taken[index]!);
            const differs = field.type === 'box' ? value !== '' : !same(field, value, held(now.values, field.key));
            if (differs && (isTheirs(field) || before.includes(field.key))) both.push(field.key);
            const ticked = field.type === 'checklist' ? parts(held(typed, field.key)) : [];
            if (ticked.some((choice) => !parts(value).includes(choice) && !parts(held(was.values, field.key)).includes(choice))) lost.push(field);
        });
    }

    return { values, mine: own, both, lost: [...new Set(lost.map((field) => field.label))] };
}
