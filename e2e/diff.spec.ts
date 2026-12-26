import { expect, test } from '@playwright/test';
import { compared, drawn, linesOf, matched, type DiffRow } from '../resources/js/diff';

/** What two texts have in common, without a browser: the compare screen draws what this says. */

const numbers = (most: number, kinds: number) =>
    Array.from({ length: Math.floor(Math.random() * most) }, () => Math.floor(Math.random() * kinds));

/** The length of a longest common subsequence, by the table every textbook has. */
function longest(a: number[], b: number[]): number {
    let above = new Array<number>(b.length + 1).fill(0);
    for (const x of a) {
        const row = [0];
        b.forEach((y, index) => row.push(x === y ? above[index]! + 1 : Math.max(above[index + 1]!, row[index]!)));
        above = row;
    }

    return above.at(-1)!;
}

test('what is matched is in order, the same on both sides, and the most there is', () => {
    for (let round = 0; round < 1000; round++) {
        const kinds = 1 + Math.floor(Math.random() * 4);
        const [a, b] = [numbers(14, kinds), numbers(14, kinds)];
        const pairs = matched(Int32Array.from(a), Int32Array.from(b), 100, { left: 1e9 })!;
        expect(pairs.length, `${a} | ${b}`).toBe(longest(a, b));
        pairs.forEach(([x, y], index) => {
            expect(a[x]).toBe(b[y]);
            if (index > 0) expect(x > pairs[index - 1]![0] && y > pairs[index - 1]![1]).toBe(true);
        });
    }
});

const side = (rows: DiffRow[], which: 'before' | 'after') =>
    rows.flatMap((row) => {
        if (row.kind === 'same') return [row.text];
        if (row.kind === 'skipped') throw new Error('nothing is left out of a short text');
        const line = row[which];
        return line ? [line.map(({ text }) => text).join('')] : [];
    });

test('each side of the comparison is the whole of its text', () => {
    const line = () => ['', '<p>One</p>', '<p>One two</p>', 'three', '<b>', 'é ü'][Math.floor(Math.random() * 6)]!;
    for (let round = 0; round < 500; round++) {
        const [a, b] = [numbers(9, 1).map(line).join('\n'), numbers(9, 1).map(line).join('\n')];
        const { rows, more, differs } = compared(a, b);
        expect(differs).toBe(a !== b);
        expect(more).toBe(0);
        expect(side(rows, 'before')).toEqual(linesOf(a));
        expect(side(rows, 'after')).toEqual(linesOf(b));
    }
});

test('the words are marked in which two lines differ', () => {
    expect(compared('<p>One two three</p>\n<p>Same</p>', '<p>One 2 three</p>\n<p>Same</p>\n<p>New</p>').rows).toEqual([
        {
            kind: 'changed',
            before: [
                { text: '<p>One ', marked: false },
                { text: 'two', marked: true },
                { text: ' three</p>', marked: false },
            ],
            after: [
                { text: '<p>One ', marked: false },
                { text: '2', marked: true },
                { text: ' three</p>', marked: false },
            ],
        },
        { kind: 'same', text: '<p>Same</p>' },
        { kind: 'changed', before: null, after: [{ text: '<p>New</p>', marked: false }] },
    ]);
    // Lines with nothing much in common stand beside each other, unmarked.
    expect(compared('Closed on Mondays.', 'Quiet!').rows).toEqual([
        {
            kind: 'changed',
            before: [{ text: 'Closed on Mondays.', marked: false }],
            after: [{ text: 'Quiet!', marked: false }],
        },
    ]);
    // A paragraph is a line, though the text has no end of one there.
    expect(linesOf('<p>a</p><p>b</p>\r\n\nc<br>d')).toEqual(['<p>a</p>', '<p>b</p>', '', 'c<br>', 'd']);
});

test('no two texts keep the browser busy', () => {
    const long = (piece: (index: number) => string) => {
        let text = '';
        for (let index = 0; text.length < 500_000; index++) text += piece(index);
        return text.slice(0, 500_000);
    };
    const pairs: [string, string][] = [
        [long((i) => `<p>Paragraph ${i} with some words in it.</p>\n`), long((i) => `<p>Paragraph ${i + 1} with a word in it.</p>\n`)],
        [long((i) => `a${i}\n`), long((i) => `b${i}\n`)],
        [long(() => '\n'), long(() => 'x\n')],
        [long(() => 'a\nb\n'), long(() => 'b\na\na\n')],
        [long(() => 'a\n'), long((i) => (i % 100 === 99 ? 'b\n' : 'a\n'))],
        [long(() => '<'), long(() => '<').slice(1) + 'x'],
        [long((i) => `w${i} `), long((i) => `v${i} `)],
        [long(() => 'a b '), long(() => 'b a a ')],
        [long((i) => (i % 100 === 99 ? 'b ' : 'a ')), long(() => 'a ')],
        [long(() => '</p'), long(() => '</p>')],
        [long(() => '<br '), long(() => '<br >')],
        [long((i) => `${i} a b c d e f\n`), long((i) => `${i} a b x d e f\n`)],
    ];
    for (const [a, b] of pairs) {
        const began = performance.now();
        const { rows, more } = compared(a, b);
        const took = performance.now() - began;
        expect(rows.length).toBeLessThanOrEqual(1000);
        expect(rows.length + more).toBeGreaterThan(0);
        // A third of a second on a quiet machine: this is no measure of it, only of "for ever".
        expect(took, `${a.slice(0, 20)} | ${b.slice(0, 20)}`).toBeLessThan(5000);
        const texts = rows.flatMap((row) => {
            if (row.kind === 'skipped') return [];
            return row.kind === 'same' ? [row.text] : [...(row.before ?? []), ...(row.after ?? [])].map(({ text }) => text);
        });
        expect(Math.max(...texts.map((text) => drawn(text).length))).toBeLessThanOrEqual(5000);
    }
    const picture = `<img src="data:image/png;base64,${'A'.repeat(400_000)}">`;
    expect(drawn(picture)).toMatch(/^<img src="data:.* … 398,\d{3} characters … A+">$/);
});
