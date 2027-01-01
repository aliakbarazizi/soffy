//! Relays questions raised while connecting to the window and waits for the answer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use serde_json::{Value, json};
use soffy_core::ssh::Prompter;
use soffy_core::ssh::connect::BoxFuture;
use soffy_core::types::{HostKeyRequest, InputRequest};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::platform::{Outgoing, Platform};

type Answer = Option<Vec<String>>;

pub struct PromptBroker {
    platform: Arc<dyn Platform>,
    pending: Mutex<HashMap<String, oneshot::Sender<Answer>>>,
}

/// Takes the question off the screen when nobody waits for its answer any
/// more, such as when the tab that was connecting got closed.
struct Asked<'a> {
    broker: &'a PromptBroker,
    request_id: String,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if self.broker.pending().remove(&self.request_id).is_some() {
            self.broker.cancel(&self.request_id);
        }
    }
}

impl PromptBroker {
    pub fn new(platform: Arc<dyn Platform>) -> Self {
        Self {
            platform,
            pending: Mutex::new(HashMap::new()),
        }
    }

    fn pending(&self) -> MutexGuard<'_, HashMap<String, oneshot::Sender<Answer>>> {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn cancel(&self, request_id: &str) {
        self.platform.send(Outgoing::Event {
            channel: "prompt:cancel",
            payload: json!({ "requestId": request_id }),
        });
    }

    pub fn answer(&self, request_id: &str, values: Answer) {
        if let Some(waiting) = self.pending().remove(request_id) {
            let _ = waiting.send(values);
        }
    }

    /// Treats every open question as declined (window closed, vault locked).
    pub fn cancel_all(&self) {
        let pending: Vec<_> = self.pending().drain().collect();
        for (request_id, waiting) in pending {
            self.cancel(&request_id);
            let _ = waiting.send(None);
        }
    }

    async fn ask(&self, kind: &str, request: impl Serialize) -> Answer {
        if !self.platform.has_window() {
            return None;
        }
        let request_id = Uuid::new_v4().to_string();
        let mut payload = serde_json::to_value(request).ok()?;
        let fields = payload.as_object_mut()?;
        fields.insert("kind".into(), Value::from(kind));
        fields.insert("requestId".into(), Value::from(request_id.clone()));

        let (answer, answered) = oneshot::channel();
        self.pending().insert(request_id.clone(), answer);
        let _asked = Asked {
            broker: self,
            request_id,
        };
        self.platform.send(Outgoing::Event {
            channel: "prompt:request",
            payload,
        });
        answered.await.ok().flatten()
    }
}

impl Prompter for PromptBroker {
    fn input(&self, request: InputRequest) -> BoxFuture<'_, Option<Vec<String>>> {
        Box::pin(self.ask("input", request))
    }

    fn host_key(&self, request: HostKeyRequest) -> BoxFuture<'_, bool> {
        Box::pin(async move { self.ask("hostkey", request).await.is_some() })
    }
}
