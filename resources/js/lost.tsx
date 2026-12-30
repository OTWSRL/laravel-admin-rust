import { router } from '@inertiajs/react';
import { useEffect, useState } from 'react';
import { Notice } from './kit';

/** For how long nothing is said once the page may be on its way out, in milliseconds. */
const LEAVES = 10_000;

/** Every form and link of the pages goes through Inertia, which says nothing when no answer comes. This line does. */
export function Lost() {
    const [says, setSays] = useState('');

    useEffect(() => {
        let left = -LEAVES;
        let waits = 0;
        let what = '';
        const clear = () => {
            window.clearTimeout(waits);
            setSays('');
        };
        router.on('start', ({ detail }) => {
            clear();
            what = detail.visit.method === 'get' ? '. Try again.' : ". It can't be told whether that was done: look before you send it again.";
        });
        window.addEventListener('popstate', clear);
        // Whoever leaves ends what is on its way, and Safari calls that an error while the page still stands. It may also go
        // on standing: what was asked for was a file, say. Then it is said a little later.
        window.addEventListener('beforeunload', () => void (left = performance.now()));
        const lost = () => {
            waits = window.setTimeout(() => setSays(`The connection was lost${what}`), left + LEAVES - performance.now());

            return false;
        };
        router.on('networkError', lost);
        // Firefox sends a PUT again by itself, and calls it answered with nothing when that is lost as well.
        router.on('httpException', ({ detail }) => detail.response.status > 0 || lost());
    }, []);

    return (
        says && (
            <div className="cms-login lost">
                <Notice type="error" role="alert" dismissible>
                    {says}
                </Notice>
            </div>
        )
    );
}
