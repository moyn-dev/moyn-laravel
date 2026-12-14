// The seam with the server, typed once: what every page shares, what a page may find in its flash, and what an error
// holds. Pages read `usePage()` with no cast. Copied from moyn-laravel-inertia's `client/inertia.ts`; the app adds
// what is its own here, such as `layoutProps`.
import type { SharedProps } from '@/types/SharedProps';

/**
 * What a page may find in `usePage().flash`. Each flash struct the server flashes (registered by `page_type!`) is
 * added in a file of its own: `declare module '@/lib/inertia' { interface Flash extends NoticesFlash {} }`.
 */
export interface Flash {}

declare module '@inertiajs/core' {
    export interface InertiaConfig {
        sharedPageProps: SharedProps;
        flashDataType: Flash;
        errorValueType: string;
    }
}
