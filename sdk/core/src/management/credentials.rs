//! In-memory credentials and single-flight rotation for a browser console instance.

use std::{cell::RefCell, future::Future, rc::Rc};

use futures::future::{FutureExt, LocalBoxFuture, Shared};
use mp_contract::Surface;
use url::Url;
use zeroize::Zeroizing;

#[derive(Clone, Default)]
pub(super) struct ManagementCredentialProvider(Rc<RefCell<State>>);

#[derive(Default)]
struct State {
    credential: Option<Rc<Credential>>,
    flight: Option<RefreshFlight>,
}

type RefreshFlight = Shared<LocalBoxFuture<'static, Option<Rc<Credential>>>>;

pub(super) struct Credential {
    lineage: Rc<()>,
    pub(super) access_token: Zeroizing<String>,
    pub(super) refresh: Option<RefreshCredential>,
}

pub(super) struct RefreshCredential {
    pub(super) surface: Surface,
    pub(super) url: Url,
    pub(super) token: Zeroizing<String>,
}

/// A rotating pair received from the console authorization service.
pub(super) struct RotatedTokens {
    pub(super) access_token: Zeroizing<String>,
    pub(super) refresh_token: Zeroizing<String>,
}

impl ManagementCredentialProvider {
    /// Install a new session or clear the current one, invalidating any outstanding flight.
    pub(super) fn replace(
        &self,
        access: Option<Zeroizing<String>>,
        refresh: Option<RefreshCredential>,
    ) {
        *self.0.borrow_mut() = State {
            credential: access.map(|access_token| {
                Rc::new(Credential {
                    lineage: Rc::new(()),
                    access_token,
                    refresh,
                })
            }),
            flight: None,
        };
    }

    /// Captures the credential used for an HTTP attempt.
    pub(super) fn current(&self) -> Option<Rc<Credential>> {
        self.0.borrow().credential.clone()
    }

    /// Shares one rotation per rejected credential and fences results from replaced sessions.
    pub(super) async fn rotate(
        &self,
        rejected: &Rc<Credential>,
        refresh: impl Future<Output = Option<RotatedTokens>> + 'static,
    ) -> Option<Rc<Credential>> {
        let flight = {
            let mut state = self.0.borrow_mut();
            let current = state.credential.as_ref()?;
            if !Rc::ptr_eq(&current.lineage, &rejected.lineage) {
                return None;
            }
            if !Rc::ptr_eq(current, rejected) {
                return Some(current.clone());
            }
            state
                .flight
                .get_or_insert_with(|| {
                    let state = Rc::downgrade(&self.0);
                    let rejected = rejected.clone();
                    let flight = async move {
                        let tokens = refresh.await;
                        let state = state.upgrade()?;
                        let mut state = state.borrow_mut();
                        if !Rc::ptr_eq(state.credential.as_ref()?, &rejected) {
                            return None;
                        }
                        let previous = rejected.refresh.as_ref()?;
                        let replacement = tokens.map(|tokens| {
                            Rc::new(Credential {
                                lineage: rejected.lineage.clone(),
                                access_token: tokens.access_token,
                                refresh: Some(RefreshCredential {
                                    surface: previous.surface,
                                    url: previous.url.clone(),
                                    token: tokens.refresh_token,
                                }),
                            })
                        });
                        state.credential = replacement.clone();
                        state.flight = None;
                        replacement
                    }
                    .boxed_local()
                    .shared();
                    let driver = flight.clone();
                    wasm_bindgen_futures::spawn_local(async move {
                        driver.await;
                    });
                    flight
                })
                .clone()
        };
        let renewed = flight.await?;
        let latest = self.current()?;
        Rc::ptr_eq(&latest.lineage, &renewed.lineage).then_some(latest)
    }
}
