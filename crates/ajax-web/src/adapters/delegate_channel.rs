#![allow(dead_code)]
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

pub(crate) const CHILD_SEPARATOR: char = '~';

static CHANNEL: OnceLock<(String, Vec<u8>)> = OnceLock::new();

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

pub(crate) fn is_child_handle(handle: &str) -> bool {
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

pub(crate) fn verify(secret: &[u8], token: &str) -> Option<String> {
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

pub(crate) fn launch_env(task_handle: &str) -> Vec<(String, String)> {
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

pub(crate) fn with_launch_env<T>(env: Vec<(String, String)>, run: impl FnOnce() -> T) -> T {
    let previous = LAUNCH_ENV.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), env));
    let result = run();
    LAUNCH_ENV.with(|slot| *slot.borrow_mut() = previous);
    result
}

pub(crate) fn current_launch_env() -> Vec<(String, String)> {
    LAUNCH_ENV.with(|slot| slot.borrow().clone())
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
    fn with_launch_env_sets_then_restores() {
        let env = vec![("K".to_string(), "V".to_string())];
        assert!(current_launch_env().is_empty());
        assert_eq!(with_launch_env(env.clone(), current_launch_env), env);
        assert!(current_launch_env().is_empty());
    }
}
