//! A small projection of the latest request for the session catalog. The same
//! fold is used for live events and for transcripts saved by earlier builds.
use super::{HarnessId, Session, SessionBinding};
use crate::harness::{cache::PromptCache, model::ViewState};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct CacheReceipt {
    binding: SessionBinding,
    selection: String,
    model: Option<String>,
    provider: Option<String>,
    request: PromptCache,
}

impl CacheReceipt {
    pub(crate) fn apply(
        latest: &mut Option<Self>,
        harness: HarnessId,
        selection: &str,
        view: &ViewState,
    ) {
        if latest.as_ref().is_some_and(|prior| {
            prior.binding.harness != harness
                || (!selection.is_empty()
                    && !prior.selection.is_empty()
                    && prior.selection != selection)
                || view
                    .remote_session_id
                    .as_ref()
                    .is_some_and(|id| *id != prior.binding.remote_id)
        }) {
            *latest = None;
        }
        if let Some(prior) = latest.as_mut()
            && prior.selection.is_empty()
            && !selection.is_empty()
        {
            prior.selection = selection.to_owned();
        }
        let (Some(remote), Some(mut request)) = (&view.remote_session_id, view.prompt_cache) else {
            return;
        };
        if let Some(prior) = latest.as_mut()
            && prior.model == view.model
            && prior.provider == view.provider
        {
            request.ttl_ms = request.ttl_ms.or(prior.request.ttl_ms);
            prior.request = request;
            return;
        }
        *latest = Some(Self {
            binding: SessionBinding {
                harness,
                remote_id: remote.clone(),
            },
            selection: selection.into(),
            model: view.model.clone(),
            provider: view.provider.clone(),
            request,
        });
    }

    pub(crate) fn for_session(&self, session: &Session) -> Option<PromptCache> {
        (session.binding.as_ref() == Some(&self.binding)
            && session.harness == self.binding.harness
            && (self.selection.is_empty() || self.selection == session.model))
            .then_some(self.request)
    }
}

impl Session {
    /// No recorded request and a request with an unknown lifetime are distinct.
    pub fn prompt_cache(&self) -> Option<PromptCache> {
        self.cache_receipt.as_ref()?.for_session(self)
    }
}
