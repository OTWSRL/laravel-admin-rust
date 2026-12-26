import '../css/admin.css';
import '../css/extra.css';
import { createInertiaApp } from '@inertiajs/react';
import type { ComponentType, ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { AdminLayout } from './layout';
import { forgetWhatNeedsAPassword } from './typed';

type Page = ComponentType & { layout?: (page: ReactNode) => ReactNode };

const pages = import.meta.glob<{ default: Page }>('./pages/*.tsx', { eager: true });

// A step back in the browser must not draw a page without asking the server whether it may still be shown.
// The browser can do so in three ways: by putting a kept document back as it was, by handing a new document
// the page that its place in the history remembers, and by handing the open document the page that another
// place remembers. The first is answered by loading the address again.
//
// The other two matter only where the browser can't encrypt its history (plain HTTP under a name): what it
// remembers elsewhere can't be read once the server has had the key thrown away. Where it can't, what a place
// in the history remembers is never used: it is dropped when a document starts, and a step to another place
// loads that address from the server.
window.addEventListener('pageshow', (event) => {
    if (event.persisted) window.location.reload();
});
if (!window.isSecureContext) {
    window.history.replaceState(null, '');
    // Registered before the pages' own listener, and the only one that runs.
    window.addEventListener(
        'popstate',
        (event) => {
            event.stopImmediatePropagation();
            window.location.reload();
        },
        true,
    );
}

forgetWhatNeedsAPassword();

void createInertiaApp({
    resolve: (name) => {
        const page = pages[`./pages/${name}.tsx`]?.default;
        if (!page) throw new Error(`The admin has no page named ${name}`);
        // Every page sits in the admin's frame unless it sets a layout of its own.
        page.layout ??= (children) => <AdminLayout>{children}</AdminLayout>;
        return page;
    },
    setup({ el, App, props }) {
        createRoot(el).render(<App {...props} />);
    },
    progress: { color: '#3858e9' },
});
