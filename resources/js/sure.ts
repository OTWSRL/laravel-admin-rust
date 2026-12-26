/** Set on the document while its page shows what is only for whoever typed their password lately. See `typed.ts`. */
export const SHOWS_MORE = 'data-shows-more';

/**
 * Asks before something is done that can't be undone. The browser's own question stops everything in the page, its
 * clocks too. So a page that has to be gone when its time is over asks in a dialog of its own.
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
        };
        says.id = 'sure';
        says.textContent = question;
        dialog.setAttribute('aria-labelledby', says.id);
        button('OK', 'button button-primary');
        button('Cancel', 'button');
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
