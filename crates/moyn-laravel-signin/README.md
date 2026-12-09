# moyn-laravel-signin

Sign-in for a Laravel for Rust application, by OpenID Connect and by GitHub. It hands the application a checked
`Identity` (provider, subject, verified email, name, username, picture) and nothing more: who may come in is the
application's rule.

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

   pub async fn redirect(Params(provider): Params<String>, session: Session, request: Request) -> laravel::Result<Redirect> {
       Ok(moyn_laravel_signin::redirect(&provider, &session, &request).await?)
   }

   pub async fn callback(Params(provider): Params<String>, session: Session, request: Request) -> laravel::Result<Response> {
       let identity = match moyn_laravel_signin::identity(&provider, &session, &request).await {
           Ok(identity) => identity,
           Err(moyn_laravel_signin::Error::Denied) => return Ok(Redirect::to("/login").into_response()),
           Err(error) => return Err(error.into()),
       };
       // Your rule: find the user by `identity.provider` and `identity.subject`, never by email alone.
       // ...
   }

   route.get("/auth/{provider}/redirect", redirect);
   route.get("/auth/{provider}/callback", callback);
   ```

3. Show the providers on the sign-in page: `moyn_laravel_signin::providers()` lists those the install offers, in
   order, each with its `name` (for `/auth/{name}/redirect`) and `label`.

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
moyn-laravel-signin = { git = "https://github.com/moyn-dev/moyn-laravel", tag = "v0.1.1", features = ["testing"] }
```

`moyn_laravel_signin::fake()` replaces the providers while you hold it: `redirect` sends to
`https://signin.fake/{name}/authorize`, and `identity` answers what you gave it, without asking a provider or
checking the session. The providers must still be configured (`with_envs`), since the fake only replaces their
answers.

```rust
let _signin = moyn_laravel_signin::fake()
    .await
    .with("google", Identity::new("google", "1043").email("ada@example.com").name("Ada"));

app.get("/auth/google/callback").await.assert_redirect_to("/");
```

`.denied("google")` answers as if they cancelled.

## Not done

- Discovery and the issuer's keys are fetched at each sign-in, not kept: sign-ins are rare, and a rotated key is
  then never missed.
- Only the ID token is read; the user info endpoint is not asked. Google's and tsidp's ID tokens carry the claims we
  need when asked for the `email` and `profile` scopes.
