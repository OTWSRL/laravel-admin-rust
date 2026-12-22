// Writes THIRD-PARTY-NOTICES.txt: the name, version, licence and licence text of every package
// that `dist/app.js` and `dist/editor.js` are built from. Their licences ask that the notice
// travels with the code, and the built files carry none.
//
//   node tools/third-party.mjs          writes the file
//   node tools/third-party.mjs --check  fails when the file isn't what the lock file gives
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const target = join(root, 'THIRD-PARTY-NOTICES.txt');

// What the two bundles are built from: the packages a build installs without its tools.
const tree = JSON.parse(
    execFileSync('npm', ['ls', '--omit=dev', '--all', '--json', '--long'], { cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }),
);
const found = new Map();
const walk = (dependencies) => {
    for (const [name, entry] of Object.entries(dependencies ?? {})) {
        if (entry.path && existsSync(entry.path)) found.set(`${name}@${entry.version}`, { name, version: entry.version, path: entry.path });
        walk(entry.dependencies);
    }
};
walk(tree.dependencies);

const text = (folder) => {
    const file = readdirSync(folder).find((entry) => /^(licen[sc]e|copying)(\.(md|txt))?$/i.test(entry));
    if (!file) return null;
    // A package that carries others inside it says so in a file of its own, and that goes along.
    const inside = readdirSync(folder).find((entry) => /^notices?(\.(md|txt))?$/i.test(entry));
    const licence = readFileSync(join(folder, file), 'utf8').trim();

    return inside ? `${licence}\n\n${readFileSync(join(folder, inside), 'utf8').trim()}` : licence;
};
const sections = [...found.values()]
    .sort((one, other) => one.name.localeCompare(other.name) || one.version.localeCompare(other.version))
    .map(({ name, version, path }) => {
        const manifest = JSON.parse(readFileSync(join(path, 'package.json'), 'utf8'));
        const licence = typeof manifest.license === 'string' ? manifest.license : (manifest.license?.type ?? 'see the package');
        const body = text(path) ?? `(The package ships no licence file. Its manifest says: ${licence}.)`;
        return `${name} ${version}\nLicence: ${licence}\n\n${body}\n`;
    });
const notices =
    'The admin\'s script (dist/app.js) and its editor (dist/editor.js) are built from the packages below.\n' +
    'Each is used under its own licence, given here in full. This file is written by tools/third-party.mjs.\n\n' +
    sections.join(`\n${'-'.repeat(78)}\n\n`);

if (process.argv.includes('--check')) {
    if (!existsSync(target) || readFileSync(target, 'utf8') !== notices) {
        console.error('THIRD-PARTY-NOTICES.txt is not what the installed packages give. Run: node tools/third-party.mjs');
        process.exit(1);
    }
} else {
    writeFileSync(target, notices);
    console.log(`${found.size} packages`);
}
