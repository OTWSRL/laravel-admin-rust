import react from '@vitejs/plugin-react';
import { build, defineConfig, type Plugin } from 'vite';

/**
 * Builds the files a page fetches only when it needs them, each as a file of its own, after the admin's script:
 * dist/editor.js, the editor for formatted text; dist/media.js, the grid of a list, the upload screen, the attachment
 * field and the chooser; dist/fields.js, the tree of tick boxes and the box of tags; dist/panels.js, what packages
 * add: the page that asks for a code, sections and settings screens; dist/settings.js, a settings screen with a field that
 * is searched or takes a file of the library; dist/password.js, which the page that sets a new
 * password loads and nothing else does; dist/revisions.js, the screen that compares two versions of a record;
 * dist/frame.js, what puts a package's own HTML into the admin's frame; and dist/box.js, the box a package has on
 * another's form. That one is built a second time, as dist/box-files.js, for a box that takes a file of the library:
 * only there is WITH_FILES true, and no other box pays for it. In the same way WITH_ALL_FIELDS is true for dist/settings.js
 * alone. No other page pays for any of them. Each is a build of its own and not another entry of the first:
 * they share nothing, and the admin's script stays one file.
 */
function onDemand(): Plugin {
    return {
        name: 'admin-on-demand',
        apply: 'build',
        async closeBundle() {
            for (const name of ['editor', 'media', 'fields', 'panels', 'settings', 'password', 'revisions', 'frame', 'box', 'box-files']) {
                await build({
                    configFile: false,
                    base: '/vendor/admin/',
                    publicDir: false,
                    logLevel: 'warn',
                    define: { WITH_FILES: String(name === 'box-files'), WITH_ALL_FIELDS: String(name === 'settings') },
                    build: {
                        outDir: 'dist',
                        emptyOutDir: false,
                        rolldownOptions: {
                            input: `resources/js/${name === 'box-files' ? 'box' : name}.ts`,
                            // The page calls what the file exports, so the file keeps it.
                            preserveEntrySignatures: 'strict',
                            output: { format: 'es', entryFileNames: `${name}.js`, codeSplitting: false },
                        },
                    },
                });
            }
        },
    };
}

// One script and one stylesheet with fixed names, and the files fetched on demand beside them, which the crate
// embeds and serves under /vendor/admin. An application that installs the crate needs no Node.
export default defineConfig({
    base: '/vendor/admin/',
    // The brand's pictures (brand/public/) are copied into dist/ as they are, beside the script.
    publicDir: 'brand/public',
    plugins: [react(), onDemand()],
    build: {
        outDir: 'dist',
        emptyOutDir: true,
        cssCodeSplit: false,
        rolldownOptions: {
            input: 'resources/js/app.tsx',
            output: {
                entryFileNames: 'app.js',
                assetFileNames: '[name][extname]',
                codeSplitting: false,
            },
        },
    },
});
