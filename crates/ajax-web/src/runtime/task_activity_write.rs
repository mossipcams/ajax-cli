use crate::runtime::bridge::RuntimeBridge;
use crate::runtime::state::WebAppState;
use crate::slices::web_session::SessionActivity;
use ajax_core::{adapters::CommandRunner, registry::Registry as _};
use std::time::SystemTime;

const SESSION_ACTIVITY_CONFLICT: &str = "cockpit state changed while reporting session activity";

impl<C, B> WebAppState<C, B>
where
    C: Clone + CommandRunner + Send + 'static,
    B: Clone + RuntimeBridge<C> + Send + 'static,
{
    pub(super) fn record_task_activity_in_place(
        &self,
        handle: &str,
        activity: SessionActivity,
    ) -> Result<bool, String> {
        let (mut context, mut bridge, base_revision, task_id, previous) = {
            let guard = self.shared();
            let Some(previous) = guard
                .context
                .registry
                .list_tasks()
                .into_iter()
                .find(|task| task.qualified_handle() == handle)
                .cloned()
            else {
                return Ok(false);
            };
            let task_id = previous.id.clone();
            (
                guard.context.clone(),
                guard.bridge.clone(),
                guard.revision,
                task_id,
                previous,
            )
        };

        crate::slices::web_session::record_session_activity(
            &mut context,
            handle,
            activity,
            SystemTime::now(),
        )?;

        let lifecycle_changed = context
            .registry
            .get_task(&task_id)
            .is_some_and(|task| task.lifecycle_status != previous.lifecycle_status);
        if lifecycle_changed {
            return Ok(false);
        }

        bridge
            .record_task_activity(&mut context, &task_id, &previous)
            .map_err(|error| error.to_string())?;

        self.adopt_after_durable_persist(base_revision, SESSION_ACTIVITY_CONFLICT, |guard| {
            guard.context = context;
            guard.bridge = bridge;
        })?;
        Ok(true)
    }
}
