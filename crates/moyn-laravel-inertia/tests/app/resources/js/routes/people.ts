// Written by `cargo run -- routes:ts` from the router: do not edit.

import { route } from '@/lib/route';

export const show = route('get', '/people/{person?}');
