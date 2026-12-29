// Called each time the plan is shown, with the element that holds it. What it returns is called when the plan is left.
export default function (page) {
    const said = page.querySelector('.floor-said');
    page.querySelector('.floor-desks').addEventListener('click', ({ target }) => {
        const who = target.dataset?.who;
        if (who !== undefined) said.textContent = who === '' ? 'Nobody sits there.' : `${who} sits there.`;
    });
    // Something that would go on after the page is left.
    document.body.classList.add('has-floor-plan');

    return () => document.body.classList.remove('has-floor-plan');
}
