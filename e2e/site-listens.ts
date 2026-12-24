import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import type { FullConfig } from '@playwright/test';

/**
 * Stops the run unless the one process listening on the application's port is the application
 * `e2e/serve.sh` started.
 *
 * Playwright starts the script and waits until the address answers. The script builds, migrates
 * and seeds before it listens, and whatever took the port in those seconds would answer in its
 * place: the tests would then type the test accounts' password into a stranger's page. The
 * script leaves its own process id, which is the application's once it has become it, and this
 * holds the port's listener against it before any test asks anything.
 */
export default function siteListens(config: FullConfig): void {
    const address = config.webServer?.url;
    if (!address || !config.configFile) {
        throw new Error("The browser tests start their own application: `webServer.url` names where it listens.");
    }
    const port = new URL(address).port;
    // The script writes its id as its last step before it becomes the application. With no such
    // file it never got that far, and whatever answers on the port is something else.
    let started = '';
    try {
        started = readFileSync(path.join(path.dirname(config.configFile), 'e2e', '.run', 'site.pid'), 'utf8').trim();
    } catch {
        started = '';
    }
    let listening: string[] = [];
    try {
        const said = execFileSync('lsof', ['-nP', `-iTCP:${port}`, '-sTCP:LISTEN', '-t'], { encoding: 'utf8' });
        listening = [...new Set(said.split('\n').filter((line) => line !== ''))];
    } catch {
        // `lsof` found no listener, and says so with a failure.
    }
    if (started === '' || listening.length !== 1 || listening[0] !== started) {
        throw new Error(
            `On port ${port} listens process ${listening.join(' ') || '(none)'}, and not the application ` +
                `e2e/serve.sh started (${started || 'it has not started one'}). No test was run against it.`,
        );
    }
}
