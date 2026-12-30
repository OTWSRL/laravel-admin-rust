const DAY = 86_400_000;

/**
 * The moment that a typed date and time (`2026-12-22T14:30`) names in the time zone `zone`, as the server reads it: of a time
 * that comes twice, where the clocks go back, it is the first; one that is skipped, where they go forward, is read as if
 * they hadn't yet. Where no zone is named, or this browser knows none of that name, the clock of this computer counts.
 */
export function momentOf(typed: string, zone?: string): number {
    try {
        if (!zone) return Date.parse(typed);
        const clock = new Intl.DateTimeFormat('en-US', {
            timeZone: zone,
            hourCycle: 'h23',
            year: 'numeric',
            month: 'numeric',
            day: 'numeric',
            hour: 'numeric',
            minute: 'numeric',
        });
        // What the clock there shows at a moment, as if it were UTC.
        const shows = (at: number) => {
            const part = Object.fromEntries(clock.formatToParts(at).map(({ type, value }) => [type, Number(value)]));

            return Date.UTC(part.year!, part.month! - 1, part.day, part.hour, part.minute);
        };
        const local = Date.parse(`${typed}Z`);
        // By how the clock went a day before, and by how it goes a day after.
        const [before, after] = [-DAY, DAY].map((by) => local - (shows(local + by) - local - by)) as [number, number];

        return shows(before) !== local && shows(after) === local ? after : before;
    } catch {
        return Date.parse(typed);
    }
}
