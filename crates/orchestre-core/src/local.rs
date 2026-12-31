//! Local model adapter. The lever stays off. This path never sends the
//! Anthropic key, and it does not change the Anthropic host.

use std::sync::atomic::AtomicBool;

use crate::clock::Clock;
use crate::provider::{CallFailure, Provider, StreamOk};

/// A provider that is not wired to a model. Selecting it fails before any call.
pub struct LocalAdapter;

impl Provider for LocalAdapter {
    fn complete(
        &self,
        _body: &[u8],
        _cancel: &AtomicBool,
        _clock: &dyn Clock,
        _on_delta: &mut dyn FnMut(u32, &str),
    ) -> Result<StreamOk, Box<CallFailure>> {
        Err(Box::new(CallFailure {
            class: "local_adapter_off".into(),
            http_status: None,
            error_type: None,
            message: Some(
                "the local adapter stays off until it is measured. No request was sent.".into(),
            ),
            request_id: None,
            retry_after_seconds: None,
            should_retry: Some(false),
            usage: None,
            estimated: false,
        }))
    }
}

/// The local adapter has no measured error table yet. Failures stop. They are not retried
/// as Anthropic failures.
pub fn local_failure_stops(class: &str) -> bool {
    class == "local_adapter_off"
}
