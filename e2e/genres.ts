/**
 * The end of the list of genres, where one that was just added stands if it is under no other. The genres are kept while
 * the server runs, so after some other tests they fill more pages than one. An address past the last page leads to it.
 */
export const LAST_GENRES = '/admin/genres?paged=9999';
