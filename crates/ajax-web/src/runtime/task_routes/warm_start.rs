use crate::runtime::bridge::RuntimeBridge;
use crate::runtime::state::WebAppState;
use crate::slices::web_session::TaskSessionDirectory;
use ajax_core::adapters::CommandRunner;
use std::sync::Arc;

pub(crate) fn warm_task_session<C, B>(
    state: WebAppState<C, B>,
    handle: String,
    prompt: Option<String>,
    request_id: String,
) where
    C: CommandRunner + Clone + Send + 'static,
    B: RuntimeBridge<C> + Clone + Send + 'static,
{
    let directory = Arc::clone(&state.task_session_directory);
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        let prepare_handle = handle.clone();
        let plan = tokio::task::spawn_blocking(move || {
            state.prepare_task_session_attach(&prepare_handle, "auto")
        })
        .await;
        let plan = match plan {
            Ok(Ok(plan)) => plan,
            Ok(Err(error)) => {
                let error_text = match error {
                    crate::slices::web_session::SessionRouteError::TaskNotFound => {
                        "task not found".to_string()
                    }
                    crate::slices::web_session::SessionRouteError::WorktreeMissing => {
                        "worktree missing".to_string()
                    }
                    crate::slices::web_session::SessionRouteError::NotOrchestrationChat => {
                        "session chat requires a provisioned ACP task".to_string()
                    }
                    crate::slices::web_session::SessionRouteError::PromotionNotSaved => {
                        "ACP Chat promotion could not be saved".to_string()
                    }
                };
                tracing::debug!(target: "ajax_web", %handle, %error_text, "warm start: no session plan");
                hold_plan_failure(&directory, &handle, prompt, request_id, error_text).await;
                return;
            }
            Err(error) => {
                tracing::debug!(target: "ajax_web", %handle, %error, "warm start: no session plan");
                hold_plan_failure(&directory, &handle, prompt, request_id, error.to_string()).await;
                return;
            }
        };
        let result = directory
            .acquire(
                &plan.qualified_handle,
                &plan.worktree_path,
                &plan.model,
                plan.agent,
            )
            .await;
        crate::adapters::health::record_stage(
            crate::adapters::health::Stage::AgentStart,
            Some(&handle),
            started.elapsed(),
            result.is_ok(),
        );
        match result {
            Ok(()) => {
                if let Some(prompt) = prompt {
                    if let Err(error) = directory
                        .submit_prompt_with_id(
                            &plan.qualified_handle,
                            request_id,
                            prompt,
                            Vec::new(),
                        )
                        .await
                    {
                        tracing::warn!(
                            target: "ajax_web",
                            %handle,
                            %error,
                            "warm start prompt submit failed"
                        );
                    }
                }
                directory.release(&plan.qualified_handle).await
            }
            Err(error) => {
                tracing::warn!(target: "ajax_web", %handle, %error, "warm start failed");
                if let Some(prompt) = prompt {
                    if let Err(save_error) = directory
                        .hold_unsent_prompt(
                            &plan.qualified_handle,
                            request_id.clone(),
                            prompt.clone(),
                            error.to_string(),
                        )
                        .await
                    {
                        tracing::warn!(
                            target: "ajax_web",
                            %handle,
                            %save_error,
                            "warm start failed to save unsent prompt"
                        );
                    }
                }
            }
        }
    });
}

async fn hold_plan_failure(
    directory: &Arc<TaskSessionDirectory>,
    handle: &str,
    prompt: Option<String>,
    request_id: String,
    error_text: String,
) {
    let Some(prompt) = prompt else {
        return;
    };
    if let Err(save_error) = directory
        .hold_unsent_prompt(handle, request_id, prompt, error_text)
        .await
    {
        tracing::warn!(
            target: "ajax_web",
            %handle,
            %save_error,
            "warm start failed to save unsent prompt"
        );
    }
}
