// Written by `cargo run -- routes:ts` from the router: do not edit.

import { route } from '@/lib/route';

export const index = route('get', '/{school}/notices');

export const reading = {
    show: route('get', '/{school}/notices/{notice}'),
};

export const write = {
    store: route('post', '/{school}/notices'),
};
