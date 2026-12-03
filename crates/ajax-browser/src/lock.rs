//! Takeover lock and stale-page tracking for agent vs user control.

use std::collections::HashSet;

use crate::{BrowserError, BrowserHub, HubEvent};

pub const USER_HAS_CONTROL: &str =
    "user has control of the browser. Stop and end your turn; you will get a message when they are done.";
pub const STALE_SNAPSHOT: &str = "The user changed the page. Call browser_snapshot first.";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum LockHolder {
    Agent,
    User(String),
}

pub(crate) struct LockState {
    holder: tokio::sync::Mutex<LockHolder>,
    stale: tokio::sync::Mutex<HashSet<String>>,
    refused: tokio::sync::Mutex<HashSet<String>>,
}

impl Default for LockState {
    fn default() -> Self {
        Self {
            holder: tokio::sync::Mutex::new(LockHolder::Agent),
            stale: tokio::sync::Mutex::new(HashSet::new()),
            refused: tokio::sync::Mutex::new(HashSet::new()),
        }
    }
}

impl BrowserHub {
    pub async fn lock(&self) -> LockHolder {
        self.inner.lock.holder.lock().await.clone()
    }

    pub async fn take(&self, handle: &str) {
        let prev = {
            let mut guard = self.inner.lock.holder.lock().await;
            let prev = guard.clone();
            if let LockHolder::User(ref other) = *guard {
                if other != handle {
                    let mut stale = self.inner.lock.stale.lock().await;
                    stale.insert(other.clone());
                }
            }
            *guard = LockHolder::User(handle.to_string());
            prev
        };
        if prev != LockHolder::User(handle.to_string()) {
            self.emit_lock(LockHolder::User(handle.to_string()));
        }
    }

    pub async fn release(&self, handle: &str) -> bool {
        let changed = {
            let mut guard = self.inner.lock.holder.lock().await;
            let LockHolder::User(ref holder) = *guard else {
                return false;
            };
            if holder != handle {
                return false;
            }
            *guard = LockHolder::Agent;
            let mut stale = self.inner.lock.stale.lock().await;
            stale.insert(handle.to_string());
            true
        };
        if changed {
            self.emit_lock(LockHolder::Agent);
        }
        changed
    }

    pub(crate) async fn require_agent_action(&self, handle: &str) -> Result<(), BrowserError> {
        let holder = self.inner.lock.holder.lock().await.clone();
        if matches!(holder, LockHolder::User(_)) {
            self.inner
                .lock
                .refused
                .lock()
                .await
                .insert(handle.to_string());
            return Err(BrowserError::UserHasControl);
        }
        let stale = self.inner.lock.stale.lock().await;
        if stale.contains(handle) {
            return Err(BrowserError::StaleSnapshot);
        }
        Ok(())
    }

    pub async fn drain_refused(&self) -> Vec<String> {
        let mut refused = self.inner.lock.refused.lock().await;
        let mut handles: Vec<String> = refused.drain().collect();
        handles.sort();
        handles
    }

    pub(crate) async fn clear_stale(&self, handle: &str) {
        self.inner.lock.stale.lock().await.remove(handle);
    }

    pub(crate) async fn require_user_lock(&self, handle: &str) -> Result<(), BrowserError> {
        let holder = self.inner.lock.holder.lock().await;
        match &*holder {
            LockHolder::User(h) if h == handle => Ok(()),
            LockHolder::User(_) => Err(BrowserError::NotLockHolder),
            LockHolder::Agent => Err(BrowserError::NotLockHolder),
        }
    }

    fn emit_lock(&self, holder: LockHolder) {
        let _ = self.inner.events.send(HubEvent::Lock { holder });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn take_marks_previous_user_stale() {
        let hub = BrowserHub::new(crate::BrowserConfig {
            profile_dir: std::env::temp_dir().join("lock-unit-a"),
            ..Default::default()
        })
        .await
        .unwrap();
        hub.take("task-a").await;
        hub.take("task-b").await;
        assert!(matches!(
            hub.require_agent_action("task-a").await,
            Err(BrowserError::UserHasControl)
        ));
        assert!(hub.release("task-b").await);
        assert!(matches!(
            hub.require_agent_action("task-a").await,
            Err(BrowserError::StaleSnapshot)
        ));
        assert!(matches!(
            hub.require_agent_action("task-b").await,
            Err(BrowserError::StaleSnapshot)
        ));
    }

    #[tokio::test]
    async fn refused_handles_drain_and_reset() {
        let hub = BrowserHub::new(crate::BrowserConfig {
            profile_dir: std::env::temp_dir().join("lock-unit-c"),
            ..Default::default()
        })
        .await
        .unwrap();
        hub.take("user-a").await;
        assert!(matches!(
            hub.require_agent_action("task-b").await,
            Err(BrowserError::UserHasControl)
        ));
        assert!(matches!(
            hub.require_agent_action("task-c").await,
            Err(BrowserError::UserHasControl)
        ));
        assert_eq!(hub.drain_refused().await, vec!["task-b", "task-c"]);
        assert!(hub.drain_refused().await.is_empty());
        assert!(hub.release("user-a").await);
        assert!(hub.require_agent_action("task-b").await.is_ok());
        assert!(hub.drain_refused().await.is_empty());
    }

    #[tokio::test]
    async fn release_wrong_holder_returns_false() {
        let hub = BrowserHub::new(crate::BrowserConfig {
            profile_dir: std::env::temp_dir().join("lock-unit-b"),
            ..Default::default()
        })
        .await
        .unwrap();
        hub.take("task-a").await;
        assert!(!hub.release("task-b").await);
        assert!(hub.release("task-a").await);
        assert_eq!(hub.lock().await, LockHolder::Agent);
    }
}
