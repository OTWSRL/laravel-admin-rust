import { deflateSync, crc32 } from 'node:zlib';
import { expect, type Locator, type Page } from '@playwright/test';
import { onDisk } from './on-disk';

/** Files of the example site's library, and a field of any form that takes one. */

/** A PNG of one colour, 64 by 48. */
function png(): Buffer {
    const chunk = (kind: string, data: Buffer) => {
        const body = Buffer.concat([Buffer.from(kind, 'latin1'), data]);
        const [length, sum] = [Buffer.alloc(4), Buffer.alloc(4)];
        length.writeUInt32BE(data.length);
        sum.writeUInt32BE(crc32(body) >>> 0);

        return Buffer.concat([length, body, sum]);
    };
    const header = Buffer.alloc(13);
    header.writeUInt32BE(64, 0);
    header.writeUInt32BE(48, 4);
    header.set([8, 2, 0, 0, 0], 8);
    const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(64 * 3, 0x44)]);

    return Buffer.concat([
        Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
        chunk('IHDR', header),
        chunk('IDAT', deflateSync(Buffer.concat(Array.from({ length: 48 }, () => row)))),
        chunk('IEND', Buffer.alloc(0)),
    ]);
}

const PDF = Buffer.from('%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n');

const sendable = (name: string) => onDisk(name, name.endsWith('.pdf') ? PDF : png());

/** Puts files into the library, on its upload screen. */
export async function upload(page: Page, ...names: string[]) {
    await page.goto('/admin/files/new');
    await expect(page.getByText('Drop files to upload')).toBeVisible();
    await page.locator('.admin-upload input[type=file]').setInputFiles(names.map(sendable));
    await expect(page.locator('.admin-uploads').getByRole('link', { name: 'Edit' })).toHaveCount(names.length);
}

/** The field for a file, by its label, and the library it opens. */
export function field(page: Page, label: string) {
    const all = page.getByRole('group', { name: label, exact: true });
    const dialog = page.getByRole('dialog', { name: label });

    return {
        all,
        dialog,
        picture: all.locator('img'),
        button: (name: string) => all.getByRole('button', { name, exact: true }),
        tile: (name: string) => dialog.getByRole('button', { name, exact: true }),
    };
}

/** Opens the library with `button`, and takes the file `name` from it. */
export async function choose(page: Page, label: string, button: string, name: string, take: string) {
    const { dialog, tile, button: named } = field(page, label);
    await named(button).click();
    const answered = page.waitForResponse((response) => {
        const asked = new URL(response.url());

        return asked.pathname.endsWith('/pick') && asked.searchParams.get('s') === name;
    });
    await dialog.getByLabel('Search media').fill(name);
    await (await answered).finished();
    await tile(name).click();
    await dialog.getByRole('button', { name: take, exact: true }).click();
    await expect(dialog).toHaveCount(0);
}

/** Whether the browser drew the picture. */
export const isDrawn = (picture: Locator) => picture.evaluate((image: HTMLImageElement) => image.complete && image.naturalWidth > 0);
