// A route of the app as a page uses it. Called with its parameters it gives the `{ url, method }` that Inertia's
// `<Link>`, `<Form>`, `useForm().submit` and `router` take, so no page writes an address or a method by hand;
// `.url(…)` gives the address alone, for a link. The helpers under `@/routes/` are written from the router by
// `cargo run -- routes:ts`: a route renamed in Rust fails `tsc` at every page that still uses it.

export type Method = 'get' | 'post' | 'put' | 'patch' | 'delete';

/** A value in an address: a school's handle or an id. */
export type Param = string | number;

type Names<P extends string> = P extends `${string}{${infer N}}${infer Rest}` ? N | Names<Rest> : never;
type Needed<N> = N extends `${string}?` ? never : N extends `*${infer K}` ? K : N;
type Optional<N> = N extends `${infer K}?` ? K : never;

/** The parameters of a pattern such as `/{school}/notices/{notice}`, each by its name. */
export type Params<P extends string> = { [K in Needed<Names<P>>]: Param } & { [K in Optional<Names<P>>]?: Param };

/** What goes after the `?`. A key whose value is `undefined`, `null` or `false` is left out; `true` is `1`. */
export type Query = Record<string, Param | boolean | null | undefined> | URLSearchParams;

export interface Options {
    query?: Query;
}

/** Where a visit goes and how: Inertia's `UrlMethodPair`. */
export interface Visit<M extends Method = Method> {
    url: string;
    method: M;
}

type Args<P extends string> = [Needed<Names<P>>] extends [never]
    ? [params?: Params<P>, options?: Options]
    : [params: Params<P>, options?: Options];

export interface Route<M extends Method, P extends string> {
    (...args: Args<P>): Visit<M>;
    url(...args: Args<P>): string;
    readonly method: M;
    readonly pattern: P;
}

export function route<M extends Method, P extends string>(method: M, pattern: P): Route<M, P> {
    const url = (...[params, options]: Args<P>): string => {
        const given = (params ?? {}) as Record<string, Param | undefined>;
        const path = pattern.replace(/\/\{([^}]+)\}/g, (_, name: string) => {
            if (name.endsWith('?')) {
                const value = given[name.slice(0, -1)];
                return value === undefined ? '' : `/${encodeURIComponent(String(value))}`;
            }
            if (name.startsWith('*')) {
                return `/${String(need(given, name.slice(1), pattern))
                    .split('/')
                    .map(encodeURIComponent)
                    .join('/')}`;
            }
            return `/${encodeURIComponent(String(need(given, name, pattern)))}`;
        });
        return (path === '' ? '/' : path) + search(options?.query);
    };
    const visit = (...args: Args<P>): Visit<M> => ({ url: url(...args), method });
    return Object.assign(visit, { url, method, pattern });
}

function need(given: Record<string, Param | undefined>, name: string, pattern: string): Param {
    const value = given[name];
    if (value === undefined) throw new Error(`${pattern} needs \`${name}\`.`);
    return value;
}

function search(query: Query | undefined): string {
    if (query === undefined) return '';
    const params = new URLSearchParams(query instanceof URLSearchParams ? query : undefined);
    if (!(query instanceof URLSearchParams)) {
        for (const [key, value] of Object.entries(query)) {
            if (value === undefined || value === null || value === false) continue;
            params.append(key, value === true ? '1' : String(value));
        }
    }
    const text = params.toString();
    return text === '' ? '' : `?${text}`;
}
