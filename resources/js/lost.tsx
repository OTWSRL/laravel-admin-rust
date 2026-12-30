import { router } from '@inertiajs/react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { firstOf, sayFirst, type First } from './away';
import { Notice } from './kit';
import { nobodyIsLetIn } from './typed';

/** For how long nothing is said once the page may be on its way out, in milliseconds. */
const LEAVES = 10_000;

/** What the server says of a change that ran into a limit or was refused, with no page beside it: see stays.rs. */
interface Said {
    message: string;
    nothing_changed: boolean;
}

/**
 * Every form and link of the pages goes through Inertia, which says nothing when no answer comes. This line does. It also
 * says what became of a change that took too long, that was refused, or that came when its sender was let in no more: the page
 * stays as it is, with what was typed. `root` is the admin's own address, which leads to whatever has to be done first.
 */
export function Lost({ root }: { root: string }) {
    const [{ says, first }, say] = useState<{ says: string; first?: First }>({ says: '' });
    const line = useRef<HTMLDivElement>(null);
    const pressed = useRef<HTMLElement | null>(null);

    // The button that is pressed again would lie under it.
    useLayoutEffect(() => {
        const [over, button] = [line, pressed].map(({ current }) => current?.getBoundingClientRect());
        if (over && button && button.bottom > over.top && button.top < over.bottom) window.scrollBy(0, button.bottom - over.top + 8);
    }, [says]);

    useEffect(() => {
        let left = -LEAVES;
        let waits = 0;
        let what = '';
        const clear = () => {
            window.clearTimeout(waits);
            say({ says: '' });
        };
        router.on('start', ({ detail }) => {
            clear();
            what = detail.visit.method === 'get' ? '. Try again.' : ". It can't be told whether that was done: look before you send it again.";
        });
        window.addEventListener('popstate', clear);
        window.addEventListener('submit', ({ submitter }) => void (pressed.current = submitter), true);
        // Whoever leaves ends what is on its way, and Safari calls that an error while the page still stands. It may also go
        // on standing: what was asked for was a file, say. Then it is said a little later.
        window.addEventListener('beforeunload', () => void (left = performance.now()));
        const lost = () => {
            waits = window.setTimeout(() => say({ says: `The connection was lost${what}` }), left + LEAVES - performance.now());

            return false;
        };
        router.on('networkError', lost);
        router.on('httpException', ({ detail: { response } }) => {
            const { data, headers, status } = response;
            const said = data as Partial<Said> | null;
            // By a header, which comes even where the rest is cut off while a long text is still on its way.
            const isOurs = headers['x-admin-asks'] || headers['x-csrf-error'];
            const comes = isOurs ? firstOf(status, (name) => headers[name]) : null;
            if (comes) {
                nobodyIsLetIn();
                say({ says: sayFirst(comes, 'nothing was saved', 'then press the button here once more'), first: comes });
            } else if (typeof said?.nothing_changed === 'boolean') say({ says: said.message! });
            // Firefox sends a PUT again by itself, and calls it answered with nothing when that is lost as well.
            else if (!status) lost();
            // What stands in front of the application says so where it isn't there, and where it is taken down for a while.
            else if (status > 501 && !headers['x-inertia']) say({ says: `The site can't answer just now${what}` });
            else return true;

            return false;
        });
    }, []);

    return (
        says && (
            <div className="cms-login lost" ref={line}>
                <Notice type="error" role="alert" dismissible>
                    <p>
                        {says}
                        {first && (
                            <>
                                {' '}
                                <a href={root} target="_blank" rel="noreferrer">
                                    {first === 'code' ? 'Type the code' : 'Sign in'}
                                </a>
                            </>
                        )}
                    </p>
                </Notice>
            </div>
        )
    );
}
