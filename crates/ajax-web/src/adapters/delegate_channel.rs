use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

pub(crate) const CHILD_SEPARATOR: char = '~';
pub(crate) const ACCESS_ENV: &str = "AJAX_DELEGATE_ACCESS";

const DELEGATE_PORT_FILE: &str = "web-delegate-port";

static CHANNEL: OnceLock<(String, Vec<u8>)> = OnceLock::new();

pub(crate) fn bind_loopback(
    state_dir: &std::path::Path,
) -> std::io::Result<tokio::net::TcpListener> {
    let saved_port = std::fs::read_to_string(state_dir.join(DELEGATE_PORT_FILE))
        .ok()
        .and_then(|value| value.trim().parse::<u16>().ok());
    let listener = match saved_port.and_then(|port| bind_socket(port).ok()) {
        Some(listener) => listener,
        None => bind_socket(0)?,
    };
    std::fs::create_dir_all(state_dir)?;
    std::fs::write(
        state_dir.join(DELEGATE_PORT_FILE),
        listener.local_addr()?.port().to_string(),
    )?;
    Ok(listener)
}

fn bind_socket(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.bind(std::net::SocketAddr::from((
        std::net::Ipv4Addr::LOCALHOST,
        port,
    )))?;
    socket.listen(1024)
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    task: String,
}

pub(crate) fn parent_handle(handle: &str) -> Option<&str> {
    let (parent, _) = handle.split_once(CHILD_SEPARATOR)?;
    if parent.is_empty() {
        None
    } else {
        Some(parent)
    }
}

pub(crate) fn owned_with_parent(handle: &str, owned: impl Fn(&str) -> bool) -> bool {
    owned(handle) || parent_handle(handle).is_some_and(&owned)
}

fn is_child_handle(handle: &str) -> bool {
    handle.contains(CHILD_SEPARATOR)
}

pub(crate) fn mint(secret: &[u8], task_handle: &str) -> Option<String> {
    let claims = Claims {
        task: task_handle.to_string(),
    };
    let header = Header::new(Algorithm::HS256);
    let key = EncodingKey::from_secret(secret).ok()?;
    encode(&header, &claims, &key).ok()
}

fn verify(secret: &[u8], token: &str) -> Option<String> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    let token_data =
        decode::<Claims>(token, &DecodingKey::from_secret(secret).ok()?, &validation).ok()?;
    let task = token_data.claims.task;
    if is_child_handle(&task) {
        return None;
    }
    Some(task)
}

pub(crate) fn configure(url: String, secret: &[u8]) {
    let _ = CHANNEL.set((url, secret.to_vec()));
}

pub(crate) fn verify_configured(token: &str) -> Option<String> {
    let (_, secret) = CHANNEL.get()?;
    verify(secret, token)
}

fn launch_env(task_handle: &str) -> Vec<(String, String)> {
    let Some((url, secret)) = CHANNEL.get() else {
        return Vec::new();
    };
    if is_child_handle(task_handle) {
        return Vec::new();
    }
    let Some(token) = mint(secret, task_handle) else {
        return Vec::new();
    };
    vec![
        ("AJAX_DELEGATE_URL".into(), url.clone()),
        ("AJAX_DELEGATE_TOKEN".into(), token),
    ]
}

thread_local! {
    static LAUNCH_ENV: std::cell::RefCell<Vec<(String, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn with_launch_env<T>(env: Vec<(String, String)>, run: impl FnOnce() -> T) -> T {
    let previous = LAUNCH_ENV.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), env));
    let result = run();
    LAUNCH_ENV.with(|slot| *slot.borrow_mut() = previous);
    result
}

pub(crate) fn with_launch_context<T>(
    handle: &str,
    extra_env: Vec<(String, String)>,
    run: impl FnOnce() -> T,
) -> T {
    let launch = || {
        let mut env = launch_env(handle);
        env.extend(extra_env);
        with_launch_env(env, run)
    };
    if is_child_handle(handle) {
        crate::adapters::session_shim::spawn::without_shim(launch)
    } else {
        launch()
    }
}

pub(crate) fn current_launch_env() -> Vec<(String, String)> {
    LAUNCH_ENV.with(|slot| slot.borrow().clone())
}

pub(crate) fn launch_env_read_only(env: &[(String, String)]) -> bool {
    env.iter()
        .any(|(key, value)| key == ACCESS_ENV && value == "read-only")
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mint_then_verify_round_trips_handle() {
        let secret = b"test-secret";
        let token = mint(secret, "repo/task-123").expect("mint");
        assert_eq!(verify(secret, &token).as_deref(), Some("repo/task-123"));
    }

    #[test]
    fn verify_with_different_secret_fails() {
        let token = mint(b"secret-a", "repo/task-123").expect("mint");
        assert!(verify(b"secret-b", &token).is_none());
    }

    #[test]
    fn tampered_token_fails() {
        let token = mint(b"secret-a", "repo/task-123").expect("mint");
        let mut chars: Vec<char> = token.chars().collect();
        let last = chars.len() - 1;
        chars[last] = if chars[last] == 'a' { 'b' } else { 'a' };
        let tampered: String = chars.into_iter().collect();
        assert!(verify(b"secret-a", &tampered).is_none());
    }

    #[test]
    fn child_handle_token_fails_verify() {
        let token = mint(b"secret-a", "repo/task~abc123").expect("mint");
        assert!(verify(b"secret-a", &token).is_none());
    }

    #[test]
    fn is_child_handle_cases() {
        assert!(is_child_handle("repo/task~abc123"));
        assert!(is_child_handle("~"));
        assert!(!is_child_handle("repo/task-123"));
        assert!(!is_child_handle(""));
    }

    #[test]
    fn parent_handle_splits_at_first_separator() {
        assert_eq!(parent_handle("web/fix~ab12"), Some("web/fix"));
        assert_eq!(parent_handle("web/fix"), None);
        assert_eq!(parent_handle("~ab"), None);
    }

    #[test]
    fn owned_with_parent_cases() {
        let owned_handles = ["web/fix", "repo/task-1"];
        let owned = |handle: &str| owned_handles.contains(&handle);
        assert!(owned_with_parent("web/fix", owned));
        assert!(owned_with_parent("web/fix~ab12", owned));
        assert!(!owned_with_parent("repo/other~xyz", owned));
        assert!(!owned_with_parent("repo/unowned", owned));
    }

    #[test]
    fn with_launch_env_sets_then_restores() {
        let env = vec![("K".to_string(), "V".to_string())];
        assert!(current_launch_env().is_empty());
        assert_eq!(with_launch_env(env.clone(), current_launch_env), env);
        assert!(current_launch_env().is_empty());
    }

    #[test]
    fn launch_env_read_only_matches_access_env() {
        assert!(!launch_env_read_only(&[]));
        assert!(launch_env_read_only(&[(
            ACCESS_ENV.to_string(),
            "read-only".to_string()
        )]));
        assert!(!launch_env_read_only(&[(
            ACCESS_ENV.to_string(),
            "write".to_string()
        )]));
    }

    #[test]
    fn with_launch_context_read_only_sets_access_env() {
        use crate::adapters::web_session_acp::LaunchPolicy;

        with_launch_context(
            "repo/task~abc",
            LaunchPolicy { read_only: true }.env(),
            || {
                assert!(current_launch_env()
                    .iter()
                    .any(|(key, value)| key == ACCESS_ENV && value == "read-only"));
                assert!(current_launch_env()
                    .iter()
                    .any(|(key, value)| { key == "INITIAL_AGENT_MODE" && value == "read-only" }));
            },
        );
    }

    #[test]
    fn with_launch_context_write_omits_access_env() {
        with_launch_context("repo/task~abc", Vec::new(), || {
            assert!(!current_launch_env()
                .iter()
                .any(|(key, _)| key == ACCESS_ENV));
        });
    }

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.subsec_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "ajax-web-delegate-channel-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::remove_dir_all(&dir).ok();
        dir
    }

    #[tokio::test]
    async fn bind_loopback_binds_localhost_and_writes_port_file() {
        let dir = scratch_dir("bind-first");
        let listener = bind_loopback(&dir).expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        assert!(addr.ip().is_loopback());
        assert_ne!(addr.port(), 0);
        let saved = std::fs::read_to_string(dir.join(DELEGATE_PORT_FILE)).expect("port file");
        assert_eq!(saved.trim(), addr.port().to_string());
        drop(listener);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn bind_loopback_reuses_saved_port_after_drop() {
        let dir = scratch_dir("bind-reuse");
        let first = bind_loopback(&dir).expect("first bind");
        let first_port = first.local_addr().expect("local_addr").port();
        drop(first);
        let second = bind_loopback(&dir).expect("second bind");
        assert_eq!(second.local_addr().expect("local_addr").port(), first_port);
        drop(second);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn bind_loopback_with_garbage_port_file_binds_and_rewrites() {
        let dir = scratch_dir("bind-garbage");
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(dir.join(DELEGATE_PORT_FILE), "not-a-port").expect("write garbage");
        let listener = bind_loopback(&dir).expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        assert!(addr.ip().is_loopback());
        let saved = std::fs::read_to_string(dir.join(DELEGATE_PORT_FILE)).expect("port file");
        assert_eq!(saved.trim(), addr.port().to_string());
        drop(listener);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn bind_loopback_reuses_port_after_connection_time_wait() {
        let dir = scratch_dir("bind-time-wait");
        let first = bind_loopback(&dir).expect("first bind");
        let first_port = first.local_addr().expect("local_addr").port();
        let client = tokio::net::TcpStream::connect(("127.0.0.1", first_port))
            .await
            .expect("connect");
        let (accepted, _addr) = first.accept().await.expect("accept");
        drop(accepted);
        drop(client);
        drop(first);
        let second = bind_loopback(&dir).expect("second bind");
        assert_eq!(second.local_addr().expect("local_addr").port(), first_port);
        drop(second);
        std::fs::remove_dir_all(&dir).ok();
    }
}
