/** What somebody has to do before the admin goes on with them: sign in again, or type a code. */
export type First = 'sign in' | 'code';

/** What an answer says of it, by its status and by what a header of it says. Nothing where it is about something else. */
export function firstOf(status: number, header: (name: string) => string | null | undefined): First | null {
    // Where a browser doesn't say that a request comes from the site's own page, the session's token says it, and a session
    // that ended is found out by that: a 403 of its own, which the header tells from the other.
    if (status !== 401 && !header('x-csrf-error')) return null;

    return header('x-admin-asks') === 'code' ? 'code' : 'sign in';
}

/** What is said to them: what was not `done`, and what they can do `then`. The page stays as it is, with what they typed. */
export function sayFirst(first: First, done: string, then: string): string {
    const [why, what] = first === 'code' ? ['A code is needed first', 'Type it'] : ['You are signed out', 'Sign in again'];

    return `${why}, so ${done}. ${what} in another tab, ${then}.`;
}
