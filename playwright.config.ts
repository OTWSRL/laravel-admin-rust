import { defineConfig } from '@playwright/test';

/** The test accounts' password. It exists only in the throwaway database e2e/serve.sh creates. */
export const PASSWORD = 'e2e-only-password-1';

// Port 8765: the starter's own 8000 is often taken by another application on the same machine.
export default defineConfig({
    testDir: 'e2e',
    workers: 1,
    reporter: 'list',
    use: { baseURL: 'http://127.0.0.1:8765' },
    webServer: {
        command: './e2e/serve.sh',
        url: 'http://127.0.0.1:8765/admin/login',
        reuseExistingServer: false,
        timeout: 600_000,
        env: { E2E_PASSWORD: PASSWORD },
    },
});
