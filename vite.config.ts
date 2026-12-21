import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

// One script and one stylesheet with fixed names, which the crate embeds and serves under
// /vendor/admin. An application that installs the crate needs no Node.
export default defineConfig({
    base: '/vendor/admin/',
    publicDir: false,
    plugins: [react()],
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
