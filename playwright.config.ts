import { defineConfig } from '@playwright/test';

/** The test accounts' password. It exists only in the throwaway database e2e/serve.sh creates. */
export const PASSWORD = 'e2e-only-password-1';

/**
 * The tests run in Chromium. One file of them is about what each browser engine does with an answer that comes
 * while it is still sending a file (e2e/places.spec.ts): with E2E_ENGINES=all it also runs in Firefox and in
 * WebKit, and fails where one of those is not installed. ./test-all.sh runs it that way, and says first how to
 * install an engine that is missing. E2E_FIREFOX names a Firefox to start when the installed build isn't the
 * one this version of Playwright looks for.
 */
const others =
    process.env.E2E_ENGINES === 'all'
        ? [
              {
                  name: 'firefox',
                  testMatch: /places\.spec\.ts/,
                  use: {
                      browserName: 'firefox' as const,
                      launchOptions: process.env.E2E_FIREFOX ? { executablePath: process.env.E2E_FIREFOX } : {},
                  },
              },
              { name: 'webkit', testMatch: /places\.spec\.ts/, use: { browserName: 'webkit' as const } },
          ]
        : [];

// Port 8765: the starter's own 8000 is often taken by another application on the same machine.
export default defineConfig({
    testDir: 'e2e',
    workers: 1,
    reporter: 'list',
    use: {
        baseURL: 'http://127.0.0.1:8765',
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
