use super::{delivery, push_payload, PushHub};
use std::sync::{Arc, OnceLock};
#[cfg(test)]
use std::sync::{Mutex, MutexGuard, PoisonError};
use web_push_native::jwt_simple::algorithms::ES256KeyPair;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PushMessage {
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) tag: String,
}

static HUB: OnceLock<Arc<PushHub>> = OnceLock::new();

#[cfg(test)]
static RECORDER: Mutex<Option<Arc<Mutex<Vec<PushMessage>>>>> = Mutex::new(None);

#[cfg(test)]
static RECORDING: Mutex<()> = Mutex::new(());

pub(crate) fn install(hub: &Arc<PushHub>) {
    let _ = HUB.set(Arc::clone(hub));
}

pub(crate) fn notify(message: PushMessage) -> bool {
    if let Some(delivered) = record(&message) {
        return delivered;
    }
    let Some(hub) = HUB.get() else {
        return false;
    };
    deliver(hub, &message)
}

#[cfg(test)]
fn record(message: &PushMessage) -> Option<bool> {
    let recorder = RECORDER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()?;
    recorder
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(message.clone());
    Some(true)
}

#[cfg(not(test))]
fn record(_message: &PushMessage) -> Option<bool> {
    None
}

#[cfg(test)]
pub(crate) struct RecordedPushes {
    _serial: MutexGuard<'static, ()>,
    messages: Arc<Mutex<Vec<PushMessage>>>,
}

#[cfg(test)]
impl RecordedPushes {
    pub(crate) fn matching(&self, fragment: &str) -> Vec<PushMessage> {
        self.messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|message| message.tag.contains(fragment))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
impl Drop for RecordedPushes {
    fn drop(&mut self) {
        *RECORDER.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(test)]
pub(crate) fn record_pushes() -> RecordedPushes {
    let serial = RECORDING.lock().unwrap_or_else(PoisonError::into_inner);
    let messages = Arc::new(Mutex::new(Vec::new()));
    *RECORDER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&messages));
    RecordedPushes {
        _serial: serial,
        messages,
    }
}

fn deliver(hub: &Arc<PushHub>, message: &PushMessage) -> bool {
    let Ok(guard) = hub.lock_inner() else {
        return false;
    };
    if guard.store.subscriptions.is_empty() {
        return false;
    }
    let Ok(key_pair) = ES256KeyPair::from_bytes(&guard.key_pair_bytes) else {
        return false;
    };
    let subscriptions = guard.store.subscriptions.clone();
    drop(guard);
    let jobs = subscriptions
        .into_iter()
        .map(|subscription| {
            let navigate = subscription
                .navigate
                .clone()
                .unwrap_or_else(|| "https://localhost/".to_string());
            delivery::PushJob {
                subscription,
                payload: serde_json::to_vec(&push_payload(
                    1,
                    &message.title,
                    &message.body,
                    &navigate,
                    &message.tag,
                ))
                .expect("delegate declarative push payload is serializable"),
                vapid_subject: navigate.trim_end_matches('/').to_string(),
            }
        })
        .collect::<Vec<_>>();
    delivery::spawn(Arc::clone(hub), key_pair, jobs);
    true
}
