// What two texts have in common and what not, for the screen that compares two versions of a record.
//
// The texts are a person's, of up to half a million characters each, and whoever wrote them may have written them to
// be slow to compare. So nothing here takes longer than its count of steps allows: where that runs out, what is left
// is shown as taken out and put in, without the words marked. That is always true, if less helpful.

/** A piece of a line, and whether it is what the line differs in. */
export interface Piece {
    text: string;
    marked: boolean;
}

/** One row of the comparison: what is on the left, what is on the right. */
export type DiffRow =
    | { kind: 'same'; text: string }
    | { kind: 'changed'; before: Piece[] | null; after: Piece[] | null }
    /** This many lines are the same on both sides and aren't shown. */
    | { kind: 'skipped'; count: number };

export interface Diff {
    rows: DiffRow[];
    /** How many rows more there are than are shown. */
    more: number;
    /** Whether the two differ at all. */
    differs: boolean;
}

/** The steps one comparison may take, for its lines and for the words in them. */
const LINE_STEPS = 4_000_000;
const WORD_STEPS = 2_000_000;
/** The most lines, and the most words of a line, that may differ before they are no longer matched up. */
const LINES_APART = 1500;
const WORDS_APART = 400;
/** The most rows shown, and how many lines stay around a change when not all are. */
const ROWS = 1000;
const AROUND = 3;
/** Below this share of a line in common, its words are not marked: they would be marked nearly all. */
const ALIKE = 0.3;

/** The end of a block of HTML, after which a line may end though the text has none there. */
const ENDS = /<\/(?:p|div|li|ul|ol|h[1-6]|tr|table|blockquote|pre|figure|section|article)>|<br ?\/?>/gi;

/** `text` as lines: by its own ends of lines, and after each block of HTML. */
export function linesOf(text: string): string[] {
    if (text === '') return [];
    const lines: string[] = [];
    for (const line of text.replace(/\r\n?/g, '\n').split('\n')) {
        let from = 0;
        for (const end of line.matchAll(ENDS)) {
            const to = end.index + end[0].length;
            lines.push(line.slice(from, to));
            from = to;
        }
        if (from < line.length || from === 0) lines.push(line.slice(from));
    }

    return lines;
}

/** A count of steps that several calls share. */
interface Budget {
    left: number;
}

/**
 * The places at which `a` and `b` hold the same, as pairs in order: a longest common subsequence, by Myers' method.
 * `null` when they are further apart than `most`, or the steps ran out.
 */
export function matched(a: Int32Array, b: Int32Array, most: number, budget: Budget): [number, number][] | null {
    const pairs: [number, number][] = [];
    let start = 0;
    while (start < a.length && start < b.length && a[start] === b[start]) pairs.push([start, start++]);
    let [endA, endB] = [a.length, b.length];
    const tail: [number, number][] = [];
    while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) tail.push([--endA, --endB]);
    const between = shortest(a.subarray(start, endA), b.subarray(start, endB), most, budget);
    if (between === null) return null;

    for (const [x, y] of between) pairs.push([x + start, y + start]);

    return pairs.concat(tail.reverse());
}

function shortest(a: Int32Array, b: Int32Array, most: number, budget: Budget): [number, number][] | null {
    const [n, m] = [a.length, b.length];
    if (n === 0 || m === 0) return [];
    const limit = Math.min(n + m, most);
    // How far each diagonal has come, and what that was before each step: the way back is read from it.
    const reach = new Int32Array(2 * limit + 3);
    const middle = limit + 1;
    const steps: Int32Array[] = [];
    for (let d = 0; d <= limit; d++) {
        steps.push(reach.slice(middle - d - 1, middle + d + 2));
        for (let k = -d; k <= d; k += 2) {
            const down = k === -d || (k !== d && reach[middle + k - 1]! < reach[middle + k + 1]!);
            let x = down ? reach[middle + k + 1]! : reach[middle + k - 1]! + 1;
            let y = x - k;
            const from = x;
            while (x < n && y < m && a[x] === b[y]) {
                x++;
                y++;
            }
            reach[middle + k] = x;
            budget.left -= 1 + x - from;
            if (x >= n && y >= m) return back(steps, n, m, d);
        }
        if (budget.left < 0) return null;
    }

    return null;
}

/** The way back from the end to the start, as the places that were passed on a diagonal. */
function back(steps: Int32Array[], n: number, m: number, last: number): [number, number][] {
    const pairs: [number, number][] = [];
    let [x, y] = [n, m];
    for (let d = last; d > 0; d--) {
        const reach = steps[d]!;
        // `reach` begins at the diagonal -d - 1.
        const at = (k: number) => reach[k + d + 1]!;
        const k = x - y;
        const down = k === -d || (k !== d && at(k - 1) < at(k + 1));
        const before = down ? k + 1 : k - 1;
        const from = at(before);
        for (const start = down ? from : from + 1; x > start; ) pairs.push([--x, --y]);
        [x, y] = [from, from - before];
    }
    while (x > 0 && y > 0) pairs.push([--x, --y]);

    return pairs.reverse();
}

/** Each of `texts` as a number, the same for the same. */
function numbered(known: Map<string, number>, texts: string[]): Int32Array {
    return Int32Array.from(texts, (text) => {
        let number = known.get(text);
        if (number === undefined) known.set(text, (number = known.size));

        return number;
    });
}

/** A line as words, the spaces between them, and every other character by itself. */
function wordsOf(line: string): string[] {
    return line.match(/\s+|[\p{L}\p{N}\p{M}_]+|[^\s\p{L}\p{N}\p{M}_]/gu) ?? [];
}

/** Two lines that stand in each other's place, with the words marked in which they differ. */
function wordsApart(before: string, after: string, budget: Budget): [Piece[], Piece[]] {
    const whole = (text: string): Piece[] => [{ text, marked: false }];
    if (budget.left < 0) return [whole(before), whole(after)];
    const [a, b] = [wordsOf(before), wordsOf(after)];
    budget.left -= a.length + b.length;
    const known = new Map<string, number>();
    const pairs = matched(numbered(known, a), numbered(known, b), WORDS_APART, budget);
    const alike = pairs?.reduce((sum, [x]) => sum + a[x]!.length, 0) ?? 0;
    if (pairs === null || alike < ALIKE * Math.max(before.length, after.length)) return [whole(before), whole(after)];

    return [marks(a, new Set(pairs.map(([x]) => x))), marks(b, new Set(pairs.map(([, y]) => y)))];
}

function marks(words: string[], same: Set<number>): Piece[] {
    const pieces: Piece[] = [];
    words.forEach((text, index) => {
        const marked = !same.has(index);
        const last = pieces.at(-1);
        if (last && last.marked === marked) last.text += text;
        else pieces.push({ text, marked });
    });

    return pieces;
}

/** `rows` without the long runs of lines that are the same, where there are more rows than are shown. */
function shortened(rows: DiffRow[]): DiffRow[] {
    if (rows.length <= ROWS / 2) return rows;
    const near = new Set<number>();
    rows.forEach((row, index) => {
        if (row.kind !== 'same') for (let at = index - AROUND; at <= index + AROUND; at++) near.add(at);
    });
    const kept: DiffRow[] = [];
    rows.forEach((row, index) => {
        const last = kept.at(-1);
        if (near.has(index)) kept.push(row);
        else if (last?.kind === 'skipped') last.count++;
        else kept.push({ kind: 'skipped', count: 1 });
    });

    return kept;
}

/** What `before` and `after` have in common and what not, line by line. */
export function compared(before: string, after: string): Diff {
    if (before === after) {
        const lines: DiffRow[] = linesOf(before).map((text) => ({ kind: 'same', text }));
        return { rows: lines.slice(0, ROWS), more: Math.max(0, lines.length - ROWS), differs: false };
    }
    const [a, b] = [linesOf(before), linesOf(after)];
    const known = new Map<string, number>();
    const [left, right] = [numbered(known, a), numbered(known, b)];
    let pairs = matched(left, right, LINES_APART, { left: LINE_STEPS });
    if (pairs === null) pairs = sameEnds(left, right);

    const words: Budget = { left: WORD_STEPS };
    const rows: DiffRow[] = [];
    let [x, y] = [0, 0];
    for (const [nextX, nextY] of [...pairs, [a.length, b.length] as [number, number]]) {
        for (; x < nextX || y < nextY; x < nextX && x++, y < nextY && y++) {
            // Past what is shown nothing is worked out, and what there is, is counted.
            const shown = rows.length <= ROWS;
            const [was, is] = [x < nextX ? a[x]! : null, y < nextY ? b[y]! : null];
            if (was !== null && is !== null && shown) {
                const [gone, come] = wordsApart(was, is, words);
                rows.push({ kind: 'changed', before: gone, after: come });
            } else {
                rows.push({
                    kind: 'changed',
                    before: was === null ? null : [{ text: was, marked: false }],
                    after: is === null ? null : [{ text: is, marked: false }],
                });
            }
        }
        if (nextX < a.length) {
            rows.push({ kind: 'same', text: a[nextX]! });
            x = nextX + 1;
            y = nextY + 1;
        }
    }
    const kept = shortened(rows);

    return { rows: kept.slice(0, ROWS), more: Math.max(0, kept.length - ROWS), differs: true };
}

/** The lines two texts begin and end with alike. */
function sameEnds(a: Int32Array, b: Int32Array): [number, number][] {
    const pairs: [number, number][] = [];
    let start = 0;
    while (start < a.length && start < b.length && a[start] === b[start]) pairs.push([start, start++]);
    const tail: [number, number][] = [];
    let [x, y] = [a.length, b.length];
    while (x > start && y > start && a[x - 1] === b[y - 1]) tail.push([--x, --y]);

    return pairs.concat(tail.reverse());
}

/** The longest piece of a line that is drawn whole, and what is left of a longer one at each end. */
const WHOLE = 5000;
const END = 1000;

/** `text` as it is drawn: a piece of a line that is very long (a picture written into the text, say) by its two ends. */
export function drawn(text: string): string {
    if (text.length <= WHOLE) return text;

    return `${text.slice(0, END)} … ${(text.length - 2 * END).toLocaleString('en')} characters … ${text.slice(-END)}`;
}
