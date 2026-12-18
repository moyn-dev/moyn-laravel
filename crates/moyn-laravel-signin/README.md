# moyn-laravel-signin

Sign-in for a Laravel for Rust application, by OpenID Connect and by GitHub. It hands the application a checked
`Identity` (provider, subject, verified email, name, username, picture) and the provider's `Token`, and can refresh
that token later. It keeps nothing: who may come in, and whether and how a token is kept, is the application's rule.

- **A provider is configured, not coded.** An OpenID Connect provider is its issuer's address. The crate finds the
  rest by discovery (`/.well-known/openid-configuration`), runs the authorization code flow with PKCE, state and
  nonce, and checks the ID token against the issuer's published keys: signature, issuer, audience, expiry, nonce.
  Google and a Tailscale tsidp are two configurations of that one flow.
- **GitHub is not OpenID Connect**, so it goes through the framework's social login (`laravel::auth::social`), and
  its profile becomes the same `Identity`. The application sees one interface for every provider.
- **Why not the framework's social login for all of it:** it does state, PKCE and the code exchange, but it hands a
  driver the ID token's claims without the token, so the signature can't be checked; and it has no nonce and no
  discovery. The OpenID Connect flow here is our own, on the framework's session, URLs and HTTP client.

## Adding it to an application

1. Add the crate and register its provider:

   ```rust
   Application::configure().with_providers(|providers| {
       providers.add(moyn_laravel_signin::SignInServiceProvider);
   })
   ```

2. Add two routes in the `web` group (the sign-in keeps its state in the session), usually for guests only:

   ```rust
   use laravel::session::Session;
   use laravel::prelude::*;

   use moyn_laravel_signin::Ask;

   pub async fn redirect(Params(provider): Params<String>, session: Session, request: Request) -> laravel::Result<Redirect> {
       Ok(moyn_laravel_signin::redirect(&provider, &Ask::default(), &session, &request).await?)
   }

   pub async fn callback(Params(provider): Params<String>, session: Session, request: Request) -> laravel::Result<Response> {
       let arrival = match moyn_laravel_signin::arrival(&provider, &session, &request).await {
           Ok(arrival) => arrival,
           Err(moyn_laravel_signin::Error::Denied) => return Ok(Redirect::to("/login").into_response()),
           Err(error) => return Err(error.into()),
       };
       // Your rule: find the user by `arrival.identity.provider` and `.subject`, never by email alone.
       // Keep `arrival.token` sealed, or drop it.
       // ...
   }

   route.get("/auth/{provider}/redirect", redirect);
   route.get("/auth/{provider}/callback", callback);
   ```

3. Show the providers on the sign-in page: `moyn_laravel_signin::providers()` lists those the install offers, in
   order, each with its `name` (for `/auth/{name}/redirect`) and `label`.

## The provider's token

`arrival.token` is the framework's `laravel::auth::social::Token` (re-exported as `moyn_laravel_signin::Token`):
access token, refresh token, expiry and scopes. GitHub always gives one; an OpenID Connect provider gives its access
token, and a refresh token when it sends one (Google only with `access_type=offline`, and only on first consent). It
prints as `[redacted]` but serializes in the clear: store it as `Encrypted<Token>`, never as it is.

To ask for more than who they are, pass an `Ask`:

```rust
let ask = Ask::default()
    .scopes(["https://www.googleapis.com/auth/drive.file"])
    .param("access_type", "offline")
    .param("prompt", "consent");
moyn_laravel_signin::redirect("google", &ask, &session, &request).await?;
```

An OpenID Connect provider is asked for `openid email profile` and then the scopes named. A GitHub App's user token
has no scopes: GitHub ignores them.

`moyn_laravel_signin::refresh(name, &token)` trades the token's refresh token for a new token, at GitHub's token
endpoint (under `GITHUB_URL`) or the one the issuer's discovery names. It waits 8 seconds at most. Where the answer
holds no new refresh token, or no scopes, the old ones are kept. Store what it returns at once: GitHub's refresh token
works once, and the old one ends as the new one is handed out.

- `Error::RefreshRefused`: the provider refused for good (`invalid_grant`, GitHub's `bad_refresh_token`), or the
  token holds no refresh token. Only a new sign-in brings a new token.
- `Error::Provider`: it could not be reached, timed out, or answered otherwise. This may pass; try again later.

A GitHub App gives refreshable user tokens (8 hours, refresh token 6 months) only with "Expire user authorization
tokens" switched on in its settings; without it the token never runs out and carries no refresh token.

## Configuring an install

Which providers an install offers comes from its environment. `SIGNIN_PROVIDERS` lists them in the order the page
shows them; each reads its client from the framework's `{NAME}_CLIENT_ID`, `{NAME}_CLIENT_SECRET` and, optionally,
`{NAME}_REDIRECT_URI`. A listed provider without its client is not offered (with a warning at boot).

```ini
SIGNIN_PROVIDERS=github,google,tailnet

GITHUB_CLIENT_ID=
GITHUB_CLIENT_SECRET=

# Google's issuer is known; only the client is needed.
GOOGLE_CLIENT_ID=
GOOGLE_CLIENT_SECRET=

# Any other name is an OpenID Connect provider by its issuer.
TAILNET_ISSUER=https://idp.example.ts.net
TAILNET_LABEL=Tailscale
TAILNET_TRUST_EMAIL=true
TAILNET_CLIENT_ID=
TAILNET_CLIENT_SECRET=
```

| Variable | What it holds |
| --- | --- |
| `SIGNIN_PROVIDERS` | The providers' names, comma separated: lower case letters, digits and dashes |
| `{NAME}_ISSUER` | The issuer's https address, exactly as its tokens name it; `google` defaults to `https://accounts.google.com` |
| `{NAME}_LABEL` | What the page calls it; `GitHub` and `Google` by default, else the name |
| `{NAME}_TRUST_EMAIL` | `true` to take every address the issuer sends as verified (see below) |

The callback address to register with each provider is `{APP_URL}/auth/{name}/callback`, unless
`{NAME}_REDIRECT_URI` names another.

### Verified email

An identity carries an email address only when the provider verified it (`email_verified`, or GitHub's verified
primary address). tsidp sends no `email_verified`: its addresses are the tailnet's login names, vouched for by the
tailnet's administrator. Set `{NAME}_TRUST_EMAIL=true` only for an issuer whose administrator the application trusts
as much as itself, such as a customer's own on their own install; anyone who administers that issuer can then claim
any address.

## Testing an application

The fake comes with the `testing` feature, so a production build never holds it. Turn it on for tests only:

```toml
[dev-dependencies]
moyn-laravel-signin = { git = "https://github.com/moyn-dev/moyn-laravel", tag = "v0.4.0", features = ["testing"] }
```

`moyn_laravel_signin::fake()` replaces the providers while you hold it: `redirect` sends to
`https://signin.fake/{name}/authorize` (with `scope` and the parameters an `Ask` names), and `arrival` answers what
you gave it, without asking a provider or checking the session. The providers must still be configured (`with_envs`), since the fake only replaces their
answers.

```rust
let _signin = moyn_laravel_signin::fake()
    .await
    .with("google", Identity::new("google", "1043").email("ada@example.com").name("Ada"));

app.get("/auth/google/callback").await.assert_redirect_to("/");
```

`.denied("google")` answers as if they cancelled. `.token("google", token)` hands a token over with the identity.
`.refreshes("google", token)`, `.refuses_refresh("google")` and `.fails_refresh("google")` set how `refresh`
answers, and `.refreshes_asked("google")` counts the refreshes asked for.

## Not done

- Discovery and the issuer's keys are fetched at each sign-in, not kept: sign-ins are rare, and a rotated key is
  then never missed.
- Nothing is stored: no table, no migration. Keeping a token, sealing it, and refreshing it once when two callers
  want it at once is the application's work.
- GitHub's `refresh_token_expires_in` is not handed back: the framework's `Token` has no place for it. A refresh
  token past its time is refused, as `Error::RefreshRefused`.
- Only the ID token is read; the user info endpoint is not asked. Google's and tsidp's ID tokens carry the claims we
  need when asked for the `email` and `profile` scopes.
