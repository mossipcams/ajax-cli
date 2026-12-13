use super::{send_command, TaskSessionCommand, TaskSessionDirectory};

impl TaskSessionDirectory {
    pub async fn flush_all(&self) {
        let senders: Vec<_> = {
            let sessions = self.sessions.lock().unwrap();
            sessions
                .values()
                .map(|entry| entry.command_tx.clone())
                .collect()
        };
        futures::future::join_all(
            senders
                .iter()
                .map(|tx| send_command(tx, |reply| TaskSessionCommand::Flush { reply })),
        )
        .await;
    }

    pub async fn close_session(&self, handle: &str) {
        let removed = {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.remove(handle)
        };
        if let Some(entry) = removed {
            let _ = entry
                .command_tx
                .send(TaskSessionCommand::Shutdown { close: true })
                .await;
            let _ = entry.join_handle.await;
        }
    }
}
