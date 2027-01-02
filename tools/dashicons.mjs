// Writes resources/js/dashicons.ts: the shapes of the editor's toolbar buttons, taken from
// WordPress's own icons (Dashicons), so that the toolbar reads as WordPress's does.
//
//   node tools/dashicons.mjs /path/to/wordpress/wp-includes/fonts/dashicons.svg
//
// Dashicons are part of WordPress, under the GNU General Public License, version 2 or later.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

// The editor's name for an icon, and WordPress's.
const ICONS = {
    bold: 'editor-bold',
    italic: 'editor-italic',
    'unordered-list': 'editor-ul',
    'ordered-list': 'editor-ol',
    quote: 'editor-quote',
    'align-left': 'editor-alignleft',
    'align-center': 'editor-aligncenter',
    'align-right': 'editor-alignright',
    link: 'admin-links',
    unlink: 'editor-unlink',
    table: 'editor-table',
    codesample: 'editor-code',
    note: 'info-outline',
    'wp-adv': 'editor-kitchensink',
    'strike-through': 'editor-strikethrough',
    'horizontal-rule': 'minus',
    'paste-text': 'editor-paste-text',
    'remove-formatting': 'editor-removeformatting',
    image: 'format-image',
    outdent: 'editor-outdent',
    indent: 'editor-indent',
    undo: 'undo',
    redo: 'redo',
    // The "Add Media" button above the editor.
    'wp-media': 'admin-media',
};

const sprite = readFileSync(process.argv[2], 'utf8');
const lines = Object.entries(ICONS).map(([name, theirs]) => {
    const symbol = new RegExp(`<symbol viewBox="0 0 20 20" id="${theirs}">(.*?)</symbol>`, 's').exec(sprite);
    if (!symbol) throw new Error(`no icon named ${theirs} in ${process.argv[2]}`);
    const paths = [...symbol[1].matchAll(/<path d="([^"]+)"\s*\/>/g)].map((path) => path[1]);
    if (paths.length === 0 || !paths.every((path) => /^[-0-9a-zA-Z., ]+$/.test(path))) throw new Error(`${theirs} is not plain paths`);
    return `    '${name}': '${paths.join(' ')}',`;
});
const target = join(dirname(fileURLToPath(import.meta.url)), '..', 'resources', 'js', 'dashicons.ts');
writeFileSync(
    target,
    '// Written by tools/dashicons.mjs from WordPress\'s Dashicons (GNU General Public License, version 2 or later).\n' +
        '// Each is the outline of one toolbar button, drawn on a square of twenty.\n' +
        `export const DASHICONS: Record<string, string> = {\n${lines.join('\n')}\n};\n`,
);
console.log(`${lines.length} icons`);
