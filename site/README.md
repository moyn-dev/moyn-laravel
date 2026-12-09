# laravel.moyn.dev

The crates' landing page: plain files in `public/`, served by a Cloudflare Worker with assets. No build step, no
framework, no Worker code.

```sh
python3 -m http.server 4319 --directory public   # look at it locally
npx wrangler@4 deploy                            # publish, from this folder
```

A push to `main` that touches `site/` deploys it (`.github/workflows/site.yml`), with the repository secrets
`CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.

When a crate is added or a release tag changes, update the page by hand: the index, the crate's section and the tag
in the `Cargo.toml` sample.
