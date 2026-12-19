//! Trusted UI port for the platform issuer's application consent.

use std::sync::{Arc, Mutex};

use mp_sdk_core::{
    developer_auth::{ConsentDecision as CoreDecision, ConsentPrompt as CorePrompt, ConsentUi},
    SdkError, SdkResult,
};
use tokio::sync::oneshot;

/// One issuer-approved permission and its display labels.
pub struct ConsentScope {
    pub scope: String,
    pub title: String,
    pub description: String,
}

/// Display data for the trusted host. It carries no OAuth handles or credentials.
pub struct ConsentPrompt {
    pub app_name: String,
    pub scopes: Vec<ConsentScope>,
}

pub enum ConsentDecision {
    /// Dismisses the request and rejects the pending approval.
    Deny,
    /// Approves a subset of the scopes displayed in this prompt.
    Approve { granted_scopes: Vec<String> },
}

/// Completes a single visible prompt. The owning SDK may end it earlier.
pub struct ConsentCallback(Mutex<Option<oneshot::Sender<CoreDecision>>>);

impl ConsentCallback {
    /// Accepts the first decision and discards duplicate or late replies.
    pub fn complete(&self, decision: ConsentDecision) {
        let sender = self.0.lock().unwrap().take();
        if let Some(sender) = sender {
            let decision = match decision {
                ConsentDecision::Deny => CoreDecision::Deny,
                ConsentDecision::Approve { granted_scopes } => {
                    CoreDecision::Approve { granted_scopes }
                }
            };
            let _ = sender.send(decision);
        }
    }
}

/// Schedules consent UI on the platform's own UI executor and returns immediately.
pub trait PlatformConsentUi: Send + Sync {
    /// Shows the issuer's display data and completes with the user's choice.
    fn show_consent(&self, prompt: ConsentPrompt, completion: Arc<ConsentCallback>);
}

pub(super) struct NativeConsentUi(pub(super) Arc<dyn PlatformConsentUi>);

#[async_trait::async_trait]
impl ConsentUi for NativeConsentUi {
    /// Waits asynchronously while the trusted UI displays the request.
    async fn decide(&self, prompt: CorePrompt) -> SdkResult<CoreDecision> {
        let (sender, receiver) = oneshot::channel();
        let completion = Arc::new(ConsentCallback(Mutex::new(Some(sender))));
        let ui = self.0.clone();
        let prompt = ConsentPrompt {
            app_name: prompt.app.name,
            scopes: prompt
                .scopes
                .into_iter()
                .map(|scope| ConsentScope {
                    scope: scope.scope,
                    title: scope.title,
                    description: scope.description,
                })
                .collect(),
        };
        tokio::task::spawn_blocking(move || ui.show_consent(prompt, completion))
            .await
            .map_err(|_| SdkError::Internal("native consent callback stopped".into()))?;
        receiver.await.map_err(|_| {
            mp_sdk_core::SdkError::api_failure(9003, "native consent prompt closed".into())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PromptCallback {
        approve: bool,
    }

    impl PlatformConsentUi for PromptCallback {
        /// Observes the exact display fields before simulating the host's action.
        fn show_consent(&self, prompt: ConsentPrompt, completion: Arc<ConsentCallback>) {
            assert_eq!(prompt.app_name, "Messaging");
            let [scope] = &prompt.scopes[..] else {
                panic!("expected one displayed scope")
            };
            assert_eq!(scope.title, "Private messages");
            assert_eq!(scope.description, "Send and receive chat messages");
            if self.approve {
                completion.complete(ConsentDecision::Approve {
                    granted_scopes: vec![scope.scope.clone()],
                });
                completion.complete(ConsentDecision::Deny);
            }
        }
    }

    /// Models the issuer's display DTO at the native boundary.
    fn prompt() -> CorePrompt {
        serde_json::from_value(serde_json::json!({
            "app": {"name": "Messaging"},
            "scopes": [{
                "scope": "im.session",
                "title": "Private messages",
                "description": "Send and receive chat messages",
            }]
        }))
        .unwrap()
    }

    /// The first response wins even when a native UI emits a second dismissal.
    #[tokio::test]
    async fn should_accept_the_first_consent_decision() {
        let ui = NativeConsentUi(Arc::new(PromptCallback { approve: true }));
        let CoreDecision::Approve { granted_scopes } = ui.decide(prompt()).await.unwrap() else {
            panic!("the first decision was approval");
        };
        assert_eq!(granted_scopes, ["im.session"]);
    }

    /// Releasing a prompt without a response does not leave a waiter behind.
    #[tokio::test]
    async fn should_cancel_when_the_native_ui_releases_the_callback() {
        let ui = NativeConsentUi(Arc::new(PromptCallback { approve: false }));
        assert!(matches!(
            ui.decide(prompt()).await,
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 9003, .. },
                ..
            })
        ));
    }
}
