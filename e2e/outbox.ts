import { appendFileSync, existsSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { expect } from '@playwright/test';

/** The file the example site puts its mail in: see site/src/outbox.rs. */
const OUTBOX = join(import.meta.dirname, '.run/storage/app/outbox.jsonl');

export interface Mail {
    to: string;
    subject: string;
    text: string;
    html: string;
}

/** From now on the site's mail reaches people: somebody reads the file. */
export function open(): void {
    appendFileSync(OUTBOX, '');
}

/** And now it reaches nobody, and what was sent is gone. */
export function shut(): void {
    rmSync(OUTBOX, { force: true });
}

/** Everything that was sent to `to`, once it is `many` mails. The newest is the last. */
export async function mailsTo(to: string, many: number): Promise<Mail[]> {
    const mails = () =>
        (existsSync(OUTBOX) ? readFileSync(OUTBOX, 'utf8') : '')
            .split('\n')
            // What stands behind the last newline is still being written.
            .slice(0, -1)
            .map((line) => JSON.parse(line) as Mail)
            .filter((mail) => mail.to === to);
    await expect.poll(() => mails().length, { message: `${many} mails to ${to}` }).toBe(many);

    return mails();
}

/** The address of the link in a mail, as its text has it to copy. */
export function linkIn(mail: Mail): string {
    return /https?:\/\/\S+#\S+/.exec(mail.text)![0];
}
