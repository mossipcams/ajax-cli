use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

const COOLDOWN: Duration = Duration::from_secs(15 * 60);

static DOWN: LazyLock<Mutex<HashMap<String, (Instant, String)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(test)]
static LOCAL_SERVER_OVERRIDE: Mutex<Option<Result<(), String>>> = Mutex::new(None);

#[cfg(test)]
static LOCAL_SERVER_TEST_LOCK: Mutex<()> = Mutex::new(());

pub(super) fn mark_down(id: &str, detail: &str) {
    mark_down_at(id, detail, Instant::now());
}

fn mark_down_at(id: &str, detail: &str, when: Instant) {
    if let Ok(mut down) = DOWN.lock() {
        if let Some((started, _)) = down.get(id) {
            if when.duration_since(*started) < COOLDOWN {
                return;
            }
        }
        down.insert(id.to_string(), (when, detail.to_string()));
    }
}

pub(super) fn mark_up(id: &str) {
    if let Ok(mut down) = DOWN.lock() {
        down.remove(id);
    }
}

pub(super) fn down_reason(id: &str) -> Option<String> {
    down_reason_at(id, Instant::now())
}

fn down_reason_at(id: &str, now: Instant) -> Option<String> {
    let mut down = DOWN.lock().ok()?;
    let entry = down.get(id)?;
    if now.duration_since(entry.0) >= COOLDOWN {
        down.remove(id);
        return None;
    }
    Some(entry.1.clone())
}

#[cfg(test)]
pub(super) fn reset_cooldowns() {
    if let Ok(mut down) = DOWN.lock() {
        down.clear();
    }
}

#[cfg(test)]
pub(super) struct LocalServerTestGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for LocalServerTestGuard {
    fn drop(&mut self) {
        if let Ok(mut override_value) = LOCAL_SERVER_OVERRIDE.lock() {
            *override_value = None;
        }
    }
}

#[cfg(test)]
pub(super) fn set_local_server_result(result: Result<(), String>) -> LocalServerTestGuard {
    {
        let mut override_value = LOCAL_SERVER_OVERRIDE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *override_value = Some(result);
    }
    LocalServerTestGuard {
        _lock: LOCAL_SERVER_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    }
}

pub(super) async fn local_server() -> Result<(), String> {
    #[cfg(test)]
    {
        if let Ok(override_value) = LOCAL_SERVER_OVERRIDE.lock() {
            if let Some(result) = &*override_value {
                return result.clone();
            }
        }
        Ok(())
    }
    #[cfg(not(test))]
    {
        let Some(root) = local_base_root() else {
            return Ok(());
        };
        let url = format!("{root}/health");
        let output = tokio::process::Command::new("curl")
            .args([
                "-s",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "--max-time",
                "3",
                &url,
            ])
            .output()
            .await;
        match output {
            Ok(output) if String::from_utf8_lossy(&output.stdout).trim() == "200" => Ok(()),
            Ok(output) => {
                let detail = String::from_utf8_lossy(&output.stdout).trim().to_string();
                Err(format!(
                    "local model server is down ({})",
                    if detail.is_empty() {
                        "no response"
                    } else {
                        &detail
                    }
                ))
            }
            Err(error) => Err(format!("local model server is down ({error})")),
        }
    }
}

pub(super) async fn local_server_settled() -> Result<(), String> {
    let mut last = Ok(());
    for attempt in 0..3 {
        match local_server().await {
            Ok(()) => return Ok(()),
            Err(error) => {
                last = Err(error);
                if attempt < 2 {
                    #[cfg(not(test))]
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    }
    last
}

#[cfg_attr(test, allow(dead_code))]
fn local_base_root() -> Option<String> {
    let home = std::env::var_os("HOME")?;
    let path = std::path::PathBuf::from(home)
        .join(".pi")
        .join("agent")
        .join("models.json");
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let local = value
        .get("providers")
        .and_then(|providers| providers.get("local"))
        .or_else(|| value.get("local"))?;
    let base_url = local.get("baseUrl").and_then(serde_json::Value::as_str)?;
    Some(normalized_root(base_url))
}

fn normalized_root(base: &str) -> String {
    let root = base.trim_end_matches('/');
    let root = root
        .strip_suffix("/v1")
        .unwrap_or(root)
        .trim_end_matches('/');
    root.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldown_expires() {
        reset_cooldowns();
        let now = Instant::now();
        mark_down_at(
            "pi/local/current",
            "unavailable",
            now - COOLDOWN - Duration::from_secs(1),
        );
        assert_eq!(down_reason_at("pi/local/current", now), None);
        mark_down_at(
            "pi/local/current",
            "unavailable",
            now - COOLDOWN + Duration::from_secs(1),
        );
        assert_eq!(
            down_reason_at("pi/local/current", now).as_deref(),
            Some("unavailable")
        );
    }

    #[test]
    fn mark_up_clears() {
        reset_cooldowns();
        mark_down("cursor/composer-2.5", "quota");
        assert_eq!(down_reason("cursor/composer-2.5").as_deref(), Some("quota"));
        mark_up("cursor/composer-2.5");
        assert_eq!(down_reason("cursor/composer-2.5"), None);
    }

    #[test]
    fn base_url_parsing_strips_v1() {
        assert_eq!(
            normalized_root("http://localhost:8080/v1"),
            "http://localhost:8080"
        );
        assert_eq!(
            normalized_root("http://localhost:8080/v1/"),
            "http://localhost:8080"
        );
        assert_eq!(
            normalized_root("http://localhost:8080/"),
            "http://localhost:8080"
        );
        assert_eq!(
            normalized_root("http://localhost:8080"),
            "http://localhost:8080"
        );
    }

    #[test]
    fn remark_inside_cooldown_does_not_extend_it() {
        reset_cooldowns();
        let start = Instant::now();
        mark_down_at("pi/local/current", "first", start);
        mark_down_at(
            "pi/local/current",
            "second",
            start + Duration::from_secs(60),
        );
        assert_eq!(
            down_reason_at("pi/local/current", start + Duration::from_secs(60)).as_deref(),
            Some("first")
        );
        assert_eq!(
            down_reason_at(
                "pi/local/current",
                start + COOLDOWN + Duration::from_secs(1)
            ),
            None
        );
    }

    #[tokio::test]
    async fn local_server_uses_test_override() {
        let _guard = set_local_server_result(Err("local model server is down (503)".to_string()));
        assert_eq!(
            local_server().await,
            Err("local model server is down (503)".to_string())
        );
        drop(_guard);
        assert_eq!(local_server().await, Ok(()));
        let _guard = set_local_server_result(Ok(()));
        assert_eq!(local_server_settled().await, Ok(()));
    }
}
