//! Providers faked for an application's tests: no provider is asked and no session is checked.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use laravel::auth::social::Token;

use crate::{Arrival, Ask, Error, Identity};

/// What each faked provider answers, held in the application's container so each test's application has its own.
#[derive(Debug, Default)]
pub(crate) struct Fakes {
    active: Mutex<Option<Faked>>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Faked {
    answers: HashMap<String, Answer>,
    tokens: HashMap<String, Token>,
    refreshes: HashMap<String, Refresh>,
    /// How many refreshes each provider was asked for, shared by every copy of the fake.
    asked: Arc<Mutex<HashMap<String, Arc<AtomicUsize>>>>,
}

#[derive(Debug, Clone)]
enum Answer {
    Identity(Identity),
    Denied,
}

#[derive(Debug, Clone)]
enum Refresh {
    Token(Token),
    Refused,
    Failed,
}

impl Faked {
    pub(crate) fn redirect(&self, name: &str, ask: &Ask) -> String {
        let mut url = url::Url::parse(&format!("https://signin.fake/{name}/authorize")).expect("a fake address");
        if !ask.asked_scopes().is_empty() || !ask.asked_params().is_empty() {
            let mut query = url.query_pairs_mut();
            if !ask.asked_scopes().is_empty() {
                query.append_pair("scope", &ask.asked_scopes().join(" "));
            }
            for (key, value) in ask.asked_params() {
                query.append_pair(key, value);
            }
        }

        url.into()
    }

    pub(crate) fn arrival(&self, name: &str) -> Result<Arrival, Error> {
        match self.answers.get(name) {
            Some(Answer::Identity(identity)) => Ok(Arrival {
                identity: Identity {
                    provider: name.to_owned(),
                    ..identity.clone()
                },
                token: self.tokens.get(name).cloned(),
            }),
            Some(Answer::Denied) => Err(Error::Denied),
            None => Err(Error::InvalidState),
        }
    }

    pub(crate) fn refresh(&self, name: &str) -> Result<Token, Error> {
        self.counter(name).fetch_add(1, Ordering::SeqCst);
        match self.refreshes.get(name) {
            Some(Refresh::Token(token)) => Ok(token.clone()),
            Some(Refresh::Refused) => Err(Error::RefreshRefused(format!("{name} refused the refresh (fake)"))),
            Some(Refresh::Failed) | None => Err(Error::Provider(format!("{name} did not answer the refresh (fake)"))),
        }
    }

    fn counter(&self, name: &str) -> Arc<AtomicUsize> {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(asked.entry(name.to_owned()).or_default())
    }
}

/// While held, [`redirect`](crate::redirect) sends to `https://signin.fake/{name}/authorize` (with `scope` and the
/// parameters an [`Ask`] names), [`arrival`](crate::arrival) answers what the fake was given, and
/// [`refresh`](crate::refresh) answers as told; a provider given nothing answers [`Error::InvalidState`] to a callback
/// and [`Error::Provider`] to a refresh. Dropping it restores the real providers. Providers must still be configured.
#[derive(Debug)]
#[must_use = "the fake ends when it is dropped"]
pub struct SignInFake {
    fakes: Arc<Fakes>,
}

impl SignInFake {
    /// The provider `name` answers with `identity`, its `provider` set to `name`, and no token unless
    /// [`token`](Self::token) gives one.
    pub fn with(self, name: &str, identity: Identity) -> Self {
        self.change(|faked| {
            faked.answers.insert(name.to_owned(), Answer::Identity(identity));
        })
    }

    /// The provider `name` hands `token` over with the identity.
    pub fn token(self, name: &str, token: Token) -> Self {
        self.change(|faked| {
            faked.tokens.insert(name.to_owned(), token);
        })
    }

    /// The provider `name` answers that they cancelled.
    pub fn denied(self, name: &str) -> Self {
        self.change(|faked| {
            faked.answers.insert(name.to_owned(), Answer::Denied);
        })
    }

    /// The provider `name` answers a refresh with `token`; what it leaves out is kept from the old one, as for real.
    pub fn refreshes(self, name: &str, token: Token) -> Self {
        self.change(|faked| {
            faked.refreshes.insert(name.to_owned(), Refresh::Token(token));
        })
    }

    /// The provider `name` refuses a refresh for good: [`Error::RefreshRefused`].
    pub fn refuses_refresh(self, name: &str) -> Self {
        self.change(|faked| {
            faked.refreshes.insert(name.to_owned(), Refresh::Refused);
        })
    }

    /// The provider `name` does not answer a refresh: [`Error::Provider`].
    pub fn fails_refresh(self, name: &str) -> Self {
        self.change(|faked| {
            faked.refreshes.insert(name.to_owned(), Refresh::Failed);
        })
    }

    /// How many refreshes the provider `name` was asked for while the fake was held.
    #[must_use]
    pub fn refreshes_asked(&self, name: &str) -> usize {
        let active = self.fakes.active.lock().unwrap_or_else(PoisonError::into_inner);
        active
            .as_ref()
            .map_or(0, |faked| faked.counter(name).load(Ordering::SeqCst))
    }

    fn change(self, change: impl FnOnce(&mut Faked)) -> Self {
        let mut active = self.fakes.active.lock().unwrap_or_else(PoisonError::into_inner);
        change(active.get_or_insert_with(Faked::default));
        drop(active);
        self
    }
}

impl Drop for SignInFake {
    fn drop(&mut self) {
        *self.fakes.active.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Fakes the providers of the application the test runs in.
///
/// # Panics
///
/// Outside an application whose providers include [`SignInServiceProvider`](crate::SignInServiceProvider).
pub async fn fake() -> SignInFake {
    let fakes = laravel::resolve::<Fakes>()
        .await
        .expect("moyn_laravel_signin::fake() needs the SignInServiceProvider");
    *fakes.active.lock().unwrap_or_else(PoisonError::into_inner) = Some(Faked::default());

    SignInFake { fakes: fakes.into() }
}

pub(crate) async fn active() -> Option<Faked> {
    let fakes = laravel::resolve::<Fakes>().await.ok()?;
    fakes.active.lock().unwrap_or_else(PoisonError::into_inner).clone()
}
