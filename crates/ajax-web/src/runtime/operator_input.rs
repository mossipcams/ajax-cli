use super::state::{WebAppState, WebSharedState};
use crate::runtime::bridge::RuntimeBridge;
use ajax_core::adapters::CommandRunner;
use std::sync::Arc;

impl<C, B> WebAppState<C, B>
where
    C: Clone + CommandRunner + Send + 'static,
    B: Clone + RuntimeBridge<C> + Send + 'static,
{
    pub(super) fn adopt_after_durable_persist(
        &self,
        base_revision: u64,
        conflict_message: &str,
        adopt: impl FnOnce(&mut WebSharedState<C, B>),
    ) -> Result<(), String> {
        let mut guard = self.shared();
        if guard.revision == base_revision {
            adopt(&mut guard);
        } else {
            let WebSharedState {
                context, bridge, ..
            } = &mut *guard;
            if !matches!(bridge.reload_registry_from_disk(context), Ok(true)) {
                return Err(conflict_message.to_string());
            }
            self.cleanup_unowned_sessions();
        }
        guard.revision = guard.revision.saturating_add(1);
        guard.cockpit_cache = None;
        Ok(())
    }
}

pub fn operator_input_sink<C, B>(
    state: &WebAppState<C, B>,
    task_handle: String,
) -> Arc<dyn Fn() + Send + Sync>
where
    C: CommandRunner + Clone + Send + Sync + 'static,
    B: RuntimeBridge<C> + Clone + Send + Sync + 'static,
{
    let state = state.clone();
    Arc::new(move || {
        state.mark_browser_cockpit_seen();
        if !{
            let guard = state.shared();
            guard
                .bridge
                .needs_operator_acknowledgment(&guard.context, &task_handle)
        } {
            return;
        }
        let (mut context, mut bridge, base_revision) = {
            let guard = state.shared();
            (guard.context.clone(), guard.bridge.clone(), guard.revision)
        };
        if !bridge
            .acknowledge_operator_input(&mut context, &task_handle)
            .unwrap_or(false)
        {
            return;
        }
        let _ = state.adopt_after_durable_persist(base_revision, "", |guard| {
            guard.context = context;
            guard.bridge = bridge;
        });
    })
}
