interface Shape {
    d: string;
    holes?: true;
}

/**
 * Drawn for this project on a 20 × 20 grid, like Dashicons. `holes` icons fill even-odd, so a
 * shape inside another cuts it out; the rest union their shapes.
 */
const shapes = {
    admin: {
        d: 'M16.38 7.66 L18.82 8.2 L18.82 11.8 L16.38 12.34 L16.17 12.86 L17.51 14.96 L14.96 17.51 L12.86 16.17 L12.34 16.38 L11.8 18.82 L8.2 18.82 L7.66 16.38 L7.14 16.17 L5.04 17.51 L2.49 14.96 L3.83 12.86 L3.62 12.34 L1.18 11.8 L1.18 8.2 L3.62 7.66 L3.83 7.14 L2.49 5.04 L5.04 2.49 L7.14 3.83 L7.66 3.62 L8.2 1.18 L11.8 1.18 L12.34 3.62 L12.86 3.83 L14.96 2.49 L17.51 5.04 L16.17 7.14ZM7.2 10a2.8 2.8 0 1 0 5.6 0a2.8 2.8 0 1 0 -5.6 0Z',
        holes: true,
    },
    dashboard: {
        d: 'M1.5 13A8.5 8.5 0 0 1 18.5 13L15.5 13A5.5 5.5 0 0 0 4.5 13ZM13.56 7.24 L14.94 8.4 L10.44 13.76 L9.06 12.6ZM8 13a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z',
    },
    // A pushpin, like Dashicons' admin-post.
    post: {
        d: 'M6 1.5H14V3.5H12.7L13.5 8.9C15.3 9.8 16.5 11.2 16.5 13H3.5C3.5 11.2 4.7 9.8 6.5 8.9L7.3 3.5H6ZM9.2 13H10.8V19H9.2Z',
    },
    plugins: { d: 'M6 1.5h2v5h-2ZM12 1.5h2v5h-2ZM4 7h12v3.5a5 5 0 0 1-5 5V19H9v-3.5a5 5 0 0 1-5-5Z' },
    users: {
        d: 'M6.4 6a3.6 3.6 0 1 0 7.2 0a3.6 3.6 0 1 0 -7.2 0ZM2.5 18.5c0-4.3 3.4-6.8 7.5-6.8s7.5 2.5 7.5 6.8Z',
    },
    settings: {
        d: 'M2 4h2.4v1.6h-2.4ZM8.6 4h9.4v1.6h-9.4ZM5 2.3h3v5h-3ZM2 9.2h9.4v1.6h-9.4ZM15.6 9.2h2.4v1.6h-2.4ZM12 7.5h3v5h-3ZM2 14.4h4.4v1.6h-4.4ZM10.6 14.4h7.4v1.6h-7.4ZM7 12.7h3v5h-3Z',
    },
    cart: {
        d: 'M1 2.5h3.2l.6 2.5H19l-2.2 7.5H6.9l.4 1.5H17v1.6H6l-3-11.5H1ZM6 17.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0 -3 0ZM13.5 17.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0 -3 0Z',
    },
    products: { d: 'M1.5 3h17v4.2h-17ZM2.8 8.4h14.4V18H2.8ZM7.5 10.2h5v1.6h-5Z', holes: true },
    payments: { d: 'M1.5 4.5h17v11h-17ZM1.5 7h17v2.2h-17ZM3.5 11.5h5v1.6h-5Z', holes: true },
    chart: { d: 'M2.5 11h3.6v7h-3.6ZM8.2 6.5h3.6v11.5h-3.6ZM13.9 2h3.6v16h-3.6Z' },
    book: {
        d: 'M10 4.8C8 3.3 5 2.8 1.5 3.4v12.8c3.4-.5 6.4 0 8.5 1.5 2.1-1.5 5.1-2 8.5-1.5V3.4C15 2.8 12 3.3 10 4.8ZM9.3 5.4h1.4v11.2h-1.4Z',
        holes: true,
    },
    groups: {
        d: 'M2.6 6.5a2.4 2.4 0 1 0 4.8 0a2.4 2.4 0 1 0 -4.8 0ZM12.6 6.5a2.4 2.4 0 1 0 4.8 0a2.4 2.4 0 1 0 -4.8 0ZM.5 15c0-3 2-4.8 4.5-4.8 1.1 0 2 .3 2.8.9-1 1.1-1.6 2.5-1.7 3.9ZM19.5 15c0-3-2-4.8-4.5-4.8-1.1 0-2 .3-2.8.9 1 1.1 1.6 2.5 1.7 3.9ZM7 7.5a3 3 0 1 0 6 0a3 3 0 1 0 -6 0ZM4.8 18.5c0-3.4 2.3-5.6 5.2-5.6s5.2 2.2 5.2 5.6Z',
    },
    media: {
        d: 'M1.5 3.5h17v13h-17ZM3.2 5.2h13.6v9.6H3.2ZM4.5 13.5l3.6-4.8 2.6 3.2 1.8-2 3 3.6ZM12.1 7.5a1.4 1.4 0 1 0 2.8 0a1.4 1.4 0 1 0 -2.8 0Z',
        holes: true,
    },
    page: {
        d: 'M4 1.5h7.5l4.5 4.5v12.5H4ZM11 2.6V6.5h3.9ZM6.2 9h7.6v1.4h-7.6ZM6.2 12h7.6v1.4h-7.6ZM6.2 15h5v1.4h-5Z',
        holes: true,
    },
    // A brush, like Dashicons' admin-appearance.
    appearance: {
        d: 'M18.7 1.3c-.9-.8-2.1-.6-3 .2L8 9.3 10.7 12l7.8-7.7c.9-.9 1-2.1.2-3ZM7 10.4c-2-.2-3.6.9-4.1 2.8-.4 1.7-.7 2.9-2.1 3.7 3.4 1.9 8.3 1.3 9-2.6.1-.5.1-.9 0-1.3Z',
    },
    tools: { d: 'M3 2.5h14v4.8h-14ZM8.7 7.3h2.6v11.2h-2.6Z' },
    megaphone: { d: 'M2 7.5h3.5L14 3v14l-8.5-4.5H2ZM6 13l1.6 5.5h2.2L8.4 13ZM15.5 8.6h3v2.8h-3Z' },
    calendar: {
        d: 'M2.5 4h15v14.5h-15ZM4 8.5h12v8.5H4ZM5.5 1.5h2v2.5h-2ZM12.5 1.5h2v2.5h-2ZM6 10.5h3v2.5h-3ZM11 10.5h3v2.5h-3Z',
        holes: true,
    },
    email: { d: 'M1.5 4h17v12.5h-17ZM3.1 5.6V14.9H16.9V5.6L10 11Z', holes: true },
    database: {
        d: 'M3 4.6a7 2.6 0 1 0 14 0a7 2.6 0 1 0 -14 0ZM3 6.8c1.4 1.3 4 1.9 7 1.9s5.6-.6 7-1.9v3.2c0 1.4-3.1 2.6-7 2.6s-7-1.2-7-2.6ZM3 12.2c1.4 1.3 4 1.9 7 1.9s5.6-.6 7-1.9v3.2c0 1.4-3.1 2.6-7 2.6s-7-1.2-7-2.6Z',
    },
} satisfies Record<string, Shape>;

/** One of the admin's built-in menu icons. */
export type AdminIconName = keyof typeof shapes;

export const ICONS: Record<AdminIconName, Shape> = shapes;
