//! Per-task MCP bearer tokens derived from a secret file.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::BrowserError;

const SECRET_LEN: usize = 32;
const SECRET_FILE: &str = "browser-mcp-secret";

pub struct McpTokens {
    secret: [u8; SECRET_LEN],
}

impl Clone for McpTokens {
    fn clone(&self) -> Self {
        Self {
            secret: self.secret,
        }
    }
}

fn lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn parse_hex(text: &str) -> Option<[u8; SECRET_LEN]> {
    if text.len() != SECRET_LEN * 2 {
        return None;
    }
    let mut out = [0u8; SECRET_LEN];
    let bytes = text.as_bytes();
    for (i, chunk) in bytes.chunks(2).enumerate() {
        let hi = (chunk[0] as char).to_digit(16)?;
        let lo = (chunk[1] as char).to_digit(16)?;
        out[i] = ((hi << 4) | lo) as u8;
    }
    Some(out)
}

fn secret_path(state_dir: &Path) -> PathBuf {
    state_dir.join(SECRET_FILE)
}

fn create_secret(state_dir: &Path) -> Result<[u8; SECRET_LEN], BrowserError> {
    fs::create_dir_all(state_dir)
        .map_err(|err| BrowserError::Connect(format!("secret dir: {err}")))?;

    let mut secret = [0u8; SECRET_LEN];
    getrandom::fill(&mut secret)
        .map_err(|err| BrowserError::Connect(format!("random secret: {err}")))?;

    let final_path = secret_path(state_dir);
    let tmp_path = state_dir.join(format!("{SECRET_FILE}.tmp.{}", std::process::id()));

    let write_result = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)?
        };
        #[cfg(not(unix))]
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(lower_hex(&secret).as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(BrowserError::Connect(format!("secret write: {err}")));
    }

    if let Err(err) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        if final_path.exists() {
            return load_secret(&final_path).map_err(|_| {
                BrowserError::Connect("secret file appeared during creation".to_string())
            });
        }
        return Err(BrowserError::Connect(format!("secret rename: {err}")));
    }

    Ok(secret)
}

fn load_secret(path: &Path) -> Result<[u8; SECRET_LEN], BrowserError> {
    let text = fs::read_to_string(path)
        .map_err(|err| BrowserError::Connect(format!("secret read: {err}")))?;
    let text = text.trim_end();
    parse_hex(text).ok_or_else(|| {
        BrowserError::Connect(format!(
            "malformed {}: expected {} hex chars",
            path.display(),
            SECRET_LEN * 2
        ))
    })
}

impl McpTokens {
    pub fn load_or_create(state_dir: &Path) -> Result<Self, BrowserError> {
        let path = secret_path(state_dir);
        let secret = match fs::read_to_string(&path) {
            Ok(_) => load_secret(&path)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => create_secret(state_dir)?,
            Err(err) => return Err(BrowserError::Connect(format!("secret read: {err}"))),
        };
        Ok(Self { secret })
    }

    pub fn task_token(&self, handle: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.secret);
        hasher.update([0x00]);
        hasher.update(handle.as_bytes());
        lower_hex(&hasher.finalize())
    }

    pub fn handle_for(
        &self,
        token: &str,
        handles: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Option<String> {
        let token_bytes = token.as_bytes();
        for handle in handles {
            let candidate = self.task_token(handle.as_ref());
            let candidate_bytes = candidate.as_bytes();
            if candidate_bytes.len() == token_bytes.len() {
                let mut diff = 0u8;
                for (a, b) in candidate_bytes.iter().zip(token_bytes.iter()) {
                    diff |= a ^ b;
                }
                if diff == 0 {
                    return Some(handle.as_ref().to_string());
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/token-tests")
            .join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fresh_dir(name: &str) -> PathBuf {
        let dir = scratch_dir(name);
        let path = dir.join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn token_is_deterministic_across_loads() {
        let dir = fresh_dir("deterministic");
        let first = McpTokens::load_or_create(&dir).unwrap();
        let second = McpTokens::load_or_create(&dir).unwrap();
        assert_eq!(first.task_token("task-1"), second.task_token("task-1"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn different_handles_give_different_tokens() {
        let dir = fresh_dir("handles");
        let tokens = McpTokens::load_or_create(&dir).unwrap();
        assert_ne!(tokens.task_token("task-1"), tokens.task_token("task-2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn different_secrets_give_different_tokens() {
        let dir_a = fresh_dir("secrets-a");
        let dir_b = fresh_dir("secrets-b");
        let a = McpTokens::load_or_create(&dir_a).unwrap();
        let b = McpTokens::load_or_create(&dir_b).unwrap();
        assert_ne!(a.task_token("task-1"), b.task_token("task-1"));
        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn handle_for_finds_handle_and_rejects_bad_tokens() {
        let dir = fresh_dir("handle-for");
        let tokens = McpTokens::load_or_create(&dir).unwrap();
        let token = tokens.task_token("task-1");
        assert_eq!(
            tokens.handle_for(&token, ["task-1", "task-2"]),
            Some("task-1".to_string())
        );
        let wrong = tokens.task_token("task-2");
        assert_eq!(
            tokens.handle_for(&wrong, ["task-1", "task-2"]),
            Some("task-2".to_string())
        );
        assert_eq!(tokens.handle_for(&wrong, ["task-1"]), None);
        let truncated = &token[..token.len() - 2];
        assert_eq!(tokens.handle_for(truncated, ["task-1"]), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn secret_file_is_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh_dir("mode");
        let _ = McpTokens::load_or_create(&dir).unwrap();
        let mode = fs::metadata(dir.join(SECRET_FILE))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_secret_errors() {
        let dir = fresh_dir("malformed");
        fs::write(dir.join(SECRET_FILE), "not-hex").unwrap();
        assert!(McpTokens::load_or_create(&dir).is_err());
        fs::write(dir.join(SECRET_FILE), "abcd").unwrap();
        assert!(McpTokens::load_or_create(&dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unicode_handle_token_is_deterministic() {
        let dir = fresh_dir("unicode");
        let tokens = McpTokens::load_or_create(&dir).unwrap();
        assert_eq!(tokens.task_token("tâche-1"), tokens.task_token("tâche-1"));
        let _ = fs::remove_dir_all(&dir);
    }
}
