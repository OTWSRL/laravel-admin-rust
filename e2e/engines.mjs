// Starts each engine the browser tests run in, and stops with how to install one that doesn't start.
//
// One file of the browser tests (places.spec.ts) is about what each engine does with an answer that comes while
// it is sending a file, and two protections of the page's script are held by one engine alone. So the whole
// test script runs that file in all three, and asks here first: a run never passes with an engine left out.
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
