//! Providers faked for an application's tests: no provider is asked and no session is checked.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::{Error, Identity};

/// What each faked provider answers, held in the application's container so each test's application has its own.
#[derive(Debug, Default)]
pub(crate) struct Fakes {
    active: Mutex<Option<Faked>>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Faked {
    answers: HashMap<String, Answer>,
}

#[derive(Debug, Clone)]
enum Answer {
    Identity(Identity),
    Denied,
}

impl Faked {
    pub(crate) fn redirect(&self, name: &str) -> String {
        format!("https://signin.fake/{name}/authorize")
    }

    pub(crate) fn identity(&self, name: &str) -> Result<Identity, Error> {
        match self.answers.get(name) {
            Some(Answer::Identity(identity)) => Ok(Identity {
                provider: name.to_owned(),
                ..identity.clone()
            }),
            Some(Answer::Denied) => Err(Error::Denied),
            None => Err(Error::InvalidState),
        }
    }
}

/// While held, [`redirect`](crate::redirect) sends to `https://signin.fake/{name}/authorize` and
/// [`identity`](crate::identity) answers what the fake was given; a provider given nothing answers
/// [`Error::InvalidState`]. Dropping it restores the real providers. Providers must still be configured.
#[derive(Debug)]
#[must_use = "the fake ends when it is dropped"]
pub struct SignInFake {
    fakes: Arc<Fakes>,
}

impl SignInFake {
    /// The provider `name` answers with `identity`, its `provider` set to `name`.
    pub fn with(self, name: &str, identity: Identity) -> Self {
        self.answer(name, Answer::Identity(identity))
    }

    /// The provider `name` answers that they cancelled.
    pub fn denied(self, name: &str) -> Self {
        self.answer(name, Answer::Denied)
    }

    fn answer(self, name: &str, answer: Answer) -> Self {
        let mut active = self.fakes.active.lock().unwrap_or_else(PoisonError::into_inner);
        active
            .get_or_insert_with(Faked::default)
            .answers
            .insert(name.to_owned(), answer);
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
