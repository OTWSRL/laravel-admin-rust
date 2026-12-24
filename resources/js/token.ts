/** The session's token, which the page sends with every change: the server refuses a change without it. */
export function token(): string {
    const cookie = document.cookie.split('; ').find((pair) => pair.startsWith('XSRF-TOKEN='));
    try {
        return cookie ? decodeURIComponent(cookie.slice('XSRF-TOKEN='.length)) : '';
    } catch {
        return '';
    }
}
