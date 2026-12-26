/** Set on the document while its page shows what is only for whoever typed their password lately. See `typed.ts`. */
export const SHOWS_MORE = 'data-shows-more';

/** Set on it while all but the page's own form is taken away, to be drawn again for the same person. */
export const DRAWS_AGAIN = 'data-draws-again';

/** Said when that begins, when what is drawn is about to be replaced, and when it is over. Cards take away what isn't typed. */
export const BARE = 'admin:bare';

/** What a card says to its page when it shows more by a press: for how many seconds, and when the press was sent. */
export const TYPED = 'admin:typed';

/** Set on the document while the answer to a press is on its way, and said when it is there. */
export const PRESSES = 'data-presses';
export const PRESSED = 'admin:pressed';

/** What became of a press whose page was loaded again meanwhile, for this tab. */
export const TOLD = 'admin-told';

/** How long the answer that does it takes no click, in milliseconds: the second of a double click may come down on it. */
const TOO_SOON = 500;

/**
 * Asks before something is done that can't be undone. The browser's own question stops everything in the page, its
 * clocks too. So a page that has to be gone when its time is over asks in a dialog of its own. Whoever held Enter a
 * moment too long, or pressed it twice, has answered No, and whoever clicked twice nothing.
 */
export function sure(question: string): Promise<boolean> {
    if (!document.documentElement.hasAttribute(SHOWS_MORE)) return Promise.resolve(window.confirm(question));

    return new Promise((answer) => {
        const dialog = document.createElement('dialog');
        const says = document.createElement('p');
        const buttons = document.createElement('p');
        const button = (label: string, look: string) => {
            const made = document.createElement('button');
            made.type = 'button';
            made.className = look;
            made.textContent = label;
            made.addEventListener('click', () => dialog.close(label));
            buttons.append(made, ' ');

            return made;
        };
        says.id = 'sure';
        says.textContent = question;
        dialog.setAttribute('aria-labelledby', says.id);
        const ok = button('OK', 'button button-primary');
        ok.disabled = true;
        window.setTimeout(() => (ok.disabled = false), TOO_SOON);
        button('Cancel', 'button').autofocus = true;
        // With Escape it closes without a word.
        dialog.addEventListener('close', () => {
            dialog.remove();
            answer(dialog.returnValue === 'OK');
        });
        dialog.append(says, buttons);
        (document.querySelector('.cms-admin') ?? document.body).append(dialog);
        dialog.showModal();
    });
}
