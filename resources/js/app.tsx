import '../css/admin.css';
import '../css/extra.css';
import { createInertiaApp } from '@inertiajs/react';
import type { ComponentType, ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { AdminLayout } from './layout';

type Page = ComponentType & { layout?: (page: ReactNode) => ReactNode };

const pages = import.meta.glob<{ default: Page }>('./pages/*.tsx', { eager: true });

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
