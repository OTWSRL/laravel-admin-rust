// Starts each engine the browser tests run in, and stops with how to install one that doesn't start.
//
// Twenty-two files of the browser tests are about what each engine does (playwright.config.ts names them): places.spec.ts with an answer that comes while
// it is sending a file, where one protection of the page's script is held by WebKit alone, pictures.spec.ts with a
// page that is answered with a load of itself as a document, adding.spec.ts with the focus of someone who
// clicks a button, which WebKit alone doesn't give to the button, library.spec.ts with a file dropped on the library a
// form's field opened, extensions.spec.ts with a sign-in in two steps and what a package adds to a page,
// dashboard.spec.ts with an answer that is read a line at a time while it comes, boxes.spec.ts with a box that a file
// of its own draws, unsaved.spec.ts with a form that is left with words in it, by a step back or a closed tab,
// meanwhile.spec.ts with an editor that is handed what somebody else wrote, away.spec.ts with a form that is answered while it is
// still on its way, and printing.spec.ts with HTML from elsewhere in a frame and a form whose fields come and go. So the
// whole test script runs those files in all three, and asks here first: a run never passes with an engine left out.
import { chromium, firefox, webkit } from '@playwright/test';

const missing = [];
for (const [name, engine] of Object.entries({ chromium, firefox, webkit })) {
    // The Firefox to start, when the installed build isn't the one this version of Playwright looks for.
    const options = name === 'firefox' && process.env.E2E_FIREFOX ? { executablePath: process.env.E2E_FIREFOX } : {};
    try {
        const browser = await engine.launch(options);
        await browser.close();
    } catch (error) {
        missing.push(name);
        console.error(`${name} did not start: ${String(error?.message ?? error).split('\n')[0]}`);
    }
}
if (missing.length > 0) {
    console.error(`The browser tests run in Chromium, Firefox and WebKit, and not every one of them starts here.`);
    console.error(`Install what is missing with:  npx playwright install ${missing.join(' ')}`);
    console.error('(or name a Firefox that is installed: E2E_FIREFOX=/path/to/firefox ./test-all.sh)');
    process.exit(1);
}
console.log('Chromium, Firefox and WebKit start.');
