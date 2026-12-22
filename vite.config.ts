import react from '@vitejs/plugin-react';
import { build, defineConfig, type Plugin } from 'vite';

/**
 * Builds the editor for formatted text as a file of its own, dist/editor.js, after the admin's script. A page
 * fetches it only when its form has such a field, so no other page pays for it. It is a second build and not a
 * second entry of the first: the two share nothing, and the admin's script stays one file.
 */
function editor(): Plugin {
    return {
        name: 'admin-editor',
        apply: 'build',
        async closeBundle() {
            await build({
                configFile: false,
                base: '/vendor/admin/',
                publicDir: false,
                logLevel: 'warn',
                build: {
                    outDir: 'dist',
                    emptyOutDir: false,
                    rolldownOptions: {
                        input: 'resources/js/editor.ts',
                        // The page calls `mount`, so the file keeps what it exports.
                        preserveEntrySignatures: 'strict',
                        output: { format: 'es', entryFileNames: 'editor.js', codeSplitting: false },
                    },
                },
            });
        },
    };
}

// One script and one stylesheet with fixed names, and the editor beside them, which the crate embeds and
// serves under /vendor/admin. An application that installs the crate needs no Node.
export default defineConfig({
    base: '/vendor/admin/',
    // The brand's pictures (brand/public/) are copied into dist/ as they are, beside the script.
    publicDir: 'brand/public',
    plugins: [react(), editor()],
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
