import { useEffect, useRef, useState } from 'react';
import { token } from './token';
import type { Kept } from './types';

/** How often a form with unsaved words is kept: once a minute, as WordPress does it. */
const EVERY = 60_000;
/** How long a save waits for an autosave that is on its way. */
const WAITS = 10_000;

type Values = Record<string, string>;

/** What the page says of the last autosave, or of the last preview. */
export interface Said {
    text: string;
    wrong: boolean;
}

const WHILE_AWAY =
    'You are signed out, so what you type is not being kept. Sign in again in another tab, and go on here.';
const NOT_ALLOWED = 'You may not change this any more, so what you type is not being kept. Copy it before you leave this page.';
const GONE = 'This is not there any more, so what you type is not being kept. Copy it before you leave this page.';
const TOO_LONG = 'What you typed could not be kept: it is too long, or you are signed out. Copy it before you leave this page.';
const FAILED = 'What you typed could not be kept just now. It is tried again in a minute.';

/** The words of the fields `keys`, in one order. */
function words(values: Values, keys: string[]): Values {
    return Object.fromEntries(keys.map((key) => [key, Object.prototype.hasOwnProperty.call(values, key) ? values[key]! : '']));
}

/** Whether there is nothing in `text`, which may be HTML, that says or shows something. */
function silent(text: string): boolean {
    if (/<(?:img|video|audio|iframe|hr|table)\b/i.test(text)) return false;

    return text
        .split('<')
        .every((part, index) => (index === 0 ? part : part.slice(part.indexOf('>') + 1)).replace(/&nbsp;|\s/g, '') === '');
}

/** A name for a form that adds a record, so that it becomes one draft also where an answer is lost on its way. */
function name(): string {
    return Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/** What is wrong, by what the server answered. */
async function wrong(answer: Response): Promise<string> {
    // Where a browser doesn't say that a request comes from the site's own page, the session's token says it, and a
    // session that ended is found out by that: a 403 of its own, which the header tells from the other.
    if (answer.status === 401 || answer.headers.has('X-CSRF-Error')) return WHILE_AWAY;
    if (answer.status === 404) return GONE;
    if (answer.status === 413) return TOO_LONG;
    if (answer.status !== 403 && answer.status !== 422) return FAILED;
    const said = (await answer.json().catch(() => null)) as { message?: unknown; error?: unknown } | null;
    const why = answer.status === 422 ? said?.message : said?.error;
    if (typeof why === 'string' && why !== '') return `What you typed is not being kept. ${why}`;

    return answer.status === 403 ? NOT_ALLOWED : FAILED;
}

/**
 * Keeps the words of a form while somebody types in it: once a minute, and only while they are other words than the
 * server has. A form nobody types in sends nothing. What is kept is never the record: that is what the form's own
 * button saves. `became` turns the form of a new record into that of the draft it became, and answers once it has.
 */
export function useAutosave({
    told,
    base,
    id,
    values,
    became,
}: {
    told: Kept | undefined;
    base: string;
    id: string | null;
    values: Values;
    became(id: string): Promise<void>;
}) {
    const [said, setSaid] = useState<Said | null>(null);
    const keeps = told?.keeps ?? [];
    // The timer runs on while the page is drawn again: what it reads is always the form as it is now.
    const latest = useRef({ id, values, keeps, became });
    latest.current = { id, values, keeps, became };
    // The words the server has, as far as this page knows: those the form was drawn with, and then what it kept.
    const known = useRef<string | null>(null);
    known.current ??= JSON.stringify(words(values, keeps));
    const mark = useRef(told?.autosave ?? null);
    const timer = useRef<number | undefined>(undefined);
    /** The mark of what this page itself has kept and hasn't saved since: the words the form holds. */
    const mine = useRef<string | null>(null);
    /** What is on its way, which answers whether it was kept. */
    const flight = useRef<{ done: Promise<boolean>; control: AbortController } | null>(null);
    /** While the form itself is being saved, and once the page is gone, nothing is kept. */
    const resting = useRef(false);
    const form = useRef<string | null>(null);

    const differs = () => JSON.stringify(words(latest.current.values, latest.current.keeps)) !== known.current;
    const arm = () => {
        if (timer.current === undefined && !resting.current && !flight.current && differs())
            timer.current = window.setTimeout(keep, EVERY);
    };
    const keep = () => {
        window.clearTimeout(timer.current);
        timer.current = undefined;
        if (resting.current || flight.current || !differs()) return;
        const { id, values, keeps } = latest.current;
        const sent = words(values, keeps);
        // A new record begins with a word in it.
        if (id === null && Object.values(sent).every(silent)) return;
        const control = new AbortController();
        const done = send(id, sent, control.signal)
            .catch(() => ({ text: FAILED, wrong: true }))
            .then((said) => {
                setSaid(said);
                return !said?.wrong;
            })
            .finally(() => {
                flight.current = null;
                arm();
            });
        flight.current = { done, control };
    };
    const send = async (id: string | null, sent: Values, signal: AbortSignal): Promise<Said | null> => {
        const answer = await fetch(id === null ? `${base}/autosave` : `${base}/${encodeURIComponent(id)}/autosave`, {
            method: 'POST',
            signal,
            credentials: 'same-origin',
            headers: {
                Accept: 'application/json',
                'Content-Type': 'application/json',
                'X-Requested-With': 'XMLHttpRequest',
                'X-XSRF-TOKEN': token(),
            },
            body: JSON.stringify({ values: sent, ...(id === null && { form: (form.current ??= name()) }) }),
        });
        if (!answer.ok) return { text: await wrong(answer), wrong: true };
        const kept = (await answer.json()) as { id?: string; mark?: string };
        if (id === null && kept.id !== undefined) await latest.current.became(kept.id);
        known.current = JSON.stringify(sent);
        mark.current = mine.current = kept.mark ?? null;
        // Words that are the record's own again are kept nowhere, and there is nothing to say of them.
        if (id !== null && kept.mark === undefined) return null;
        const now = new Date().toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });

        return { text: `Draft saved at ${now}.`, wrong: false };
    };

    // Each time the form has changed. Nothing is sent by this: a clock is set, if none runs.
    useEffect(arm, [values]);
    useEffect(() => {
        resting.current = false;
        return () => {
            resting.current = true;
            window.clearTimeout(timer.current);
            timer.current = undefined;
        };
    }, []);

    return {
        said,
        /** Whether there is a word in the form that is kept. */
        typed: () => !Object.values(words(latest.current.values, latest.current.keeps)).every(silent),
        /** The mark of what was kept of this form, for the save that ends it. */
        mark: () => mark.current,
        /** Whether something is on its way that a save has to wait for. */
        flying: () => flight.current !== null,
        /**
         * Keeps the words at once, for a preview of them. Answers whose words they are now: those of the record
         * `id`, or of what is kept beside it under `mark`. `null` where they are on this page alone: they could not be
         * kept, or there are none.
         */
        async now(): Promise<{ id: string; mark: string | null } | null> {
            const late = new Promise<false>((give) => window.setTimeout(() => give(false), WAITS));
            // What is on its way holds the words of a moment ago.
            if (flight.current) await Promise.race([flight.current.done, late]);
            if (differs()) {
                keep();
                if (!flight.current || !(await Promise.race([flight.current.done, late]))) return null;
            }
            const { id } = latest.current;

            return id === null ? null : { id, mark: mine.current };
        },
        /**
         * Keeps the words at once, beside a record that somebody else has saved meanwhile, which holds `now`. Answers whether
         * they are kept: not where they are the record's own.
         */
        async beside(now: Values): Promise<boolean> {
            known.current = JSON.stringify(words(now, latest.current.keeps));
            keep();

            return (await flight.current?.done) ?? false;
        },
        /** Stops keeping, and answers once nothing is on its way any more. */
        async rest() {
            resting.current = true;
            window.clearTimeout(timer.current);
            timer.current = undefined;
            const flying = flight.current;
            if (!flying) return;
            await Promise.race([flying.done, new Promise((done) => window.setTimeout(done, WAITS))]);
            flying.control.abort();
        },
        /** Goes on, after a save. One that was made has ended what was kept. */
        goOn(saved: boolean) {
            resting.current = false;
            if (saved) {
                mark.current = mine.current = null;
                known.current = JSON.stringify(words(latest.current.values, latest.current.keeps));
                setSaid(null);
            }
            arm();
        },
    };
}
