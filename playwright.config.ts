import { defineConfig } from '@playwright/test';

/** The test accounts' password. It exists only in the throwaway database e2e/serve.sh creates. */
export const PASSWORD = 'e2e-only-password-1';

/**
 * The tests run in Chromium. Twenty-two files of them are about what each browser engine does: with an answer that comes
 * while it is still sending a file (e2e/places.spec.ts), with a page that is answered with a load of itself as
 * a document, whose pictures its policy then lets through or refuses (e2e/pictures.spec.ts), with the focus of
 * someone who clicks a button (e2e/adding.spec.ts), with a file dropped on the library a form's field opened
 * (e2e/library.spec.ts), with a sign-in in two steps and what packages add to a page (e2e/extensions.spec.ts), with
 * a link whose secret stands behind the `#`, also one that is sent on (e2e/lost-password.spec.ts), with HTML from
 * elsewhere in a frame, and a form whose fields come and go (e2e/printing.spec.ts), and with a form that is kept while
 * somebody types in it, and becomes another page's under their hands (e2e/history.spec.ts), with a preview in a tab
 * that a click opens before its page is known (e2e/on-site.spec.ts), with a page of a package's own HTML, styles and
 * script (e2e/own-page.spec.ts), with a form that is answered before anybody read it, or not at all
 * (e2e/leaving.spec.ts), with an answer that is read a line at a time while it comes (e2e/dashboard.spec.ts), and with a
 * box that a file of its own draws and that a draft made of the form leaves as it is (e2e/boxes.spec.ts).
 * A picture of the library in such a box is drawn by a second file (e2e/box-files.spec.ts). And with a form that is left with
 * words in it, by a link, a step back or the browser alone (e2e/unsaved.spec.ts), with an editor that is handed what somebody
 * else wrote, or goes on with what stands in it (e2e/meanwhile.spec.ts), and with a form that is answered while it is still on
 * its way, since nobody is signed in any more (e2e/away.spec.ts). And with
 * the days on which the clocks change, in a zone that isn't the browser's own (e2e/zone.spec.ts), with a settings screen
 * that takes a picture and a choice that is searched for, by the keys alone (e2e/settings-fields.spec.ts), with the
 * browser's own picker for a colour beside the box it is typed in (e2e/color.spec.ts), with a menu that styles alone keep in
 * the window or move along with the page (e2e/menu.spec.ts), and with the HTML that the editor's buttons for a table, a code
 * sample and a note write (e2e/editor-blocks.spec.ts).
 * With E2E_ENGINES=all those twenty-two also run in Firefox and in WebKit, and fail where one of those is not installed.
 * ./test-all.sh runs them that way, and says first how to install an engine that is missing. E2E_FIREFOX names a
 * Firefox to start when the installed build isn't the one this version of Playwright looks for.
 */
const everyEngine = /(adding|away|box-files|boxes|color|dashboard|editor-blocks|extensions|history|leaving|library|lost-password|meanwhile|menu|on-site|own-page|places|pictures|printing|settings-fields|unsaved|zone)\.spec\.ts/;
const others =
    process.env.E2E_ENGINES === 'all'
        ? [
              {
                  name: 'firefox',
                  testMatch: everyEngine,
                  use: {
                      browserName: 'firefox' as const,
                      launchOptions: process.env.E2E_FIREFOX ? { executablePath: process.env.E2E_FIREFOX } : {},
                  },
              },
              { name: 'webkit', testMatch: everyEngine, use: { browserName: 'webkit' as const } },
          ]
        : [];

// Port 8765: the starter's own 8000 is often taken by another application on the same machine.
export default defineConfig({
    testDir: 'e2e',
    // Before the first test: the one listener on the port is the application `webServer` started.
    globalSetup: './e2e/site-listens.ts',
    workers: 1,
    reporter: 'list',
    // How long a test waits for something to come, and how long it may run in all. The usual five
    // seconds are a clock of the test's own: on a machine that is busy with other work the editor's
    // file (1.5 MB) can take longer than that to arrive and start, and the tests that wait for it
    // then fail for a reason that is not the admin's. A thing that never comes still fails; a
    // thing that must be absent is looked for at once, whatever these say.
    timeout: 120_000,
    expect: { timeout: 20_000 },
    use: {
        baseURL: 'http://127.0.0.1:8765',
        // On GitHub nobody can look at the browser: what a failed test did and saw is kept with the run.
        trace: process.env.CI ? 'retain-on-failure' : 'off',
    },
    projects: [
        {
            name: 'chromium',
            use: {
                // One test visits the admin under a name that isn't this machine's own. No such name exists,
                // so the browser is told where it leads.
                launchOptions: { args: ['--host-resolver-rules=MAP admin.example.test 127.0.0.1'] },
            },
        },
        ...others,
    ],
    webServer: {
        command: './e2e/serve.sh',
        url: 'http://127.0.0.1:8765/admin/login',
        reuseExistingServer: false,
        timeout: 600_000,
        env: { E2E_PASSWORD: PASSWORD },
    },
});
