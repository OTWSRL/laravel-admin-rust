// The page behind the link that sets a new password: resources/views/new-password.html has its words. The server is
// told the link's secret in the body of a request and nowhere else, and decides everything: nothing here is a check.

import { token } from './token';

const here = window.location;
// Of the letters a link is made of, from the start: a mail service may have hung something of its own on the end.
const link = /^#([0-9]+\.[0-9]+\.[0-9a-f]+)/.exec(here.hash)?.[1];
// Out of the address, before anything else is loaded or a person copies it from there.
if (here.hash) window.history.replaceState(null, '', here.pathname);

const by = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const boxes = [by<HTMLInputElement>('pass1'), by<HTMLInputElement>('pass2')] as const;
const button = document.querySelector<HTMLButtonElement>('button[type="submit"]')!;

function show(part: string): void {
    for (const one of document.querySelectorAll<HTMLElement>('[data-part]')) one.hidden = one.dataset.part !== part;
}

function wrong(why: string): void {
    const said = by('wrong');
    said.hidden = !why;
    said.firstElementChild!.textContent = why;
}

interface Answer {
    email?: string | null;
    dead?: boolean;
    wrong?: string;
    to?: string | null;
}

/** What the server answers, or null when it can't be had: then the page says so and keeps what was typed. */
async function ask(path: string, body: object, then: string, again = true): Promise<Answer | null> {
    try {
        const answer = await fetch(path, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json', Accept: 'application/json', 'X-XSRF-TOKEN': token() },
            body: JSON.stringify({ link, ...body }),
        });
        if (answer.ok) return (await answer.json()) as Answer;
        // The page stood open for longer than its session: loading it again brings a new one.
        if (answer.headers.has('x-csrf-error') && again && (await fetch(here.pathname)).ok) return await ask(path, body, then, false);
    } catch {
        // Said below, as every other answer that can't be used.
    }
    wrong(`That didn't work. Wait a minute and ${then}.`);

    return null;
}

async function start(): Promise<void> {
    if (!link) return show('none');
    const answer = await ask(`${here.pathname}/link`, {}, 'open the link in the email again');
    // Without an answer there is nothing to type yet: the person opens the link again.
    if (!answer) return;
    if (!answer.email) return show('dead');
    by('whose').textContent = answer.email;
    by<HTMLInputElement>('account').value = answer.email;
    show('form');
    boxes[0].focus();
}

by<HTMLInputElement>('show').addEventListener('change', (event) => {
    for (const box of boxes) box.type = (event.target as HTMLInputElement).checked ? 'text' : 'password';
});

document.querySelector('form')!.addEventListener('submit', async (event) => {
    event.preventDefault();
    wrong('');
    if (boxes[0].value !== boxes[1].value) {
        wrong("The two passwords aren't the same. Type the new one twice.");
        return boxes[1].focus();
    }
    button.disabled = true;
    // As JSON inside the JSON: the server takes white space off the ends of every value, and a password may begin with it.
    const answer = await ask(here.pathname, { password: JSON.stringify(boxes[0].value) }, 'try again');
    button.disabled = false;
    if (!answer) return;
    if (answer.wrong) {
        wrong(answer.wrong);
        return boxes[0].focus();
    }
    // A password manager offers to keep a password when its form is gone.
    if (answer.dead) return show('dead');
    if (answer.to) return here.replace(answer.to);
    show('done');
});

void start();
