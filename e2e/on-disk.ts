import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { test } from '@playwright/test';

/**
 * A file on the disk for a test to choose, as a person's is, by its path. The next run clears its folder.
 *
 * Playwright takes a file out of the memory of a test as well. But where it also stands between the page and the server
 * (`page.route`), WebKit now and then sends such a file empty: 16 of 1,200 did, and of a file on the disk none.
 */
export function onDisk(name: string, bytes: Buffer): string {
    const path = test.info().outputPath(name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, bytes);

    return path;
}
