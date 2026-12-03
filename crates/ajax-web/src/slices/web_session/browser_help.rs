use std::sync::OnceLock;

use super::super::task_session::TaskSessionCommand;
use super::{send_command, TaskSessionDirectory};

type BrowserHelpHook = Box<dyn Fn(String, bool) + Send + Sync>;

static BROWSER_HELP_HOOK: OnceLock<BrowserHelpHook> = OnceLock::new();

pub(crate) fn set_browser_help_hook(hook: BrowserHelpHook) {
    let _ = BROWSER_HELP_HOOK.set(hook);
}

pub(crate) fn invoke_browser_help_hook(handle: &str, approved: bool) {
    if let Some(hook) = BROWSER_HELP_HOOK.get() {
        hook(handle.to_string(), approved);
    }
}

impl TaskSessionDirectory {
    pub async fn inject_help(
        &self,
        handle: &str,
        title: String,
        detail: String,
        needs_headed: bool,
    ) -> Result<String, String> {
        let tx = self.command_tx(handle)?;
        send_command(&tx, |reply| TaskSessionCommand::InjectHelp {
            title,
            detail,
            needs_headed,
            reply,
        })
        .await
        .map_err(|error| error.to_string())?
    }
}
