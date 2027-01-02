/** Sends something to the site, and asks for JSON: a page to go to would be no answer to a script. */
function send(address, body) {
    const token = /(?:^|; )XSRF-TOKEN=([^;]*)/.exec(document.cookie)?.[1] ?? '';

    return fetch(address, {
        method: 'POST',
        headers: {
            'Content-Type': 'application/json',
            Accept: 'application/json',
            'X-XSRF-TOKEN': decodeURIComponent(token),
        },
        body: JSON.stringify(body),
    }).catch(() => Response.error());
}

/** What an answer says of itself. One that never came has no words. */
const words = async (answer) => (await answer.json().catch(() => null))?.message ?? "That didn't work. Try again.";

/** Has the password typed where the page stands. Says whether it was: with Cancel and with Escape it isn't. */
function password(dialog, why) {
    const form = dialog.querySelector('form');
    const field = dialog.querySelector('input');
    const wrong = dialog.querySelector('.floor-wrong');
    dialog.querySelector('#floor-why').textContent = why;
    form.onsubmit = async (event) => {
        event.preventDefault();
        const answer = await send('/admin/confirm', { password: field.value });
        field.value = '';
        if (answer.ok) return dialog.close('typed');
        wrong.textContent = await words(answer);
        field.focus();
    };
    dialog.querySelector('.floor-cancel').onclick = () => dialog.close('');
    dialog.returnValue = '';
    wrong.textContent = '';
    dialog.showModal();

    return new Promise((done) => {
        dialog.addEventListener('close', () => done(dialog.returnValue === 'typed'), { once: true });
    });
}

// Called each time the plan is shown, with the element that holds it. What it returns is called when the plan is left.
export default function (page, { unsaved }) {
    const said = page.querySelector('.floor-said');
    page.querySelector('.floor-desks').addEventListener('click', ({ target }) => {
        const who = target.dataset?.who;
        if (who !== undefined) said.textContent = who === '' ? 'Nobody sits there.' : `${who} sits there.`;
    });
    page.querySelector('.floor-clear').addEventListener('click', async ({ target }) => {
        const clear = () => send(`/admin/floor-plan/${target.dataset.floor}/clear`, {});
        let answer = await clear();
        // Once the password is typed, the same is sent once more.
        if (answer.status === 423 && (await password(page.querySelector('dialog'), await words(answer)))) {
            answer = await clear();
        }
        said.textContent = answer.ok ? 'The floor is empty.' : 'Nothing was changed.';
        for (const desk of answer.ok ? page.querySelectorAll('.floor-desks li') : []) {
            desk.querySelector('button').dataset.who = '';
            desk.lastChild.textContent = ' Free';
        }
    });
    // A name that was typed and has no desk yet would be lost. The admin asks before the plan is left.
    const seat = page.querySelector('#floor-seat');
    const fields = [...seat.querySelectorAll('input')];
    seat.addEventListener('input', () => unsaved(fields.some((field) => field.value !== field.defaultValue)));
    // Something that would go on after the page is left.
    document.body.classList.add('has-floor-plan');

    return () => document.body.classList.remove('has-floor-plan');
}
