use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

use super::claude_signed_in;

const WEEK_SECONDS: i64 = 7 * 24 * 60 * 60;
const DAY_SECONDS: i64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClaudeLogin {
    signed_in: Option<bool>,
    ends_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoginKind {
    Container,
    Host,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoginState {
    Expired,
    SignedOut,
    Valid,
    Undetermined,
}

pub(crate) fn parse_claude_login(stdout: &str) -> Option<ClaudeLogin> {
    let signed_in = claude_signed_in(stdout)?;
    let ends_at = serde_json::from_str::<Value>(stdout)
        .ok()
        .and_then(|value| {
            value
                .get("loginExpiresAt")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .and_then(|value| parse_login_expires_at(&value));
    Some(ClaudeLogin {
        signed_in: Some(signed_in),
        ends_at,
    })
}

pub(crate) fn current_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .unwrap_or(0)
}

pub(crate) fn combine_claude_logins(
    container: Option<ClaudeLogin>,
    host: Option<ClaudeLogin>,
    now: i64,
    sandbox_on: bool,
) -> (Option<bool>, Option<String>) {
    let container_state = container
        .as_ref()
        .map_or(LoginState::Undetermined, |login| login_state(login, now));
    let host_state = host
        .as_ref()
        .map_or(LoginState::Undetermined, |login| login_state(login, now));
    let signed_in = if matches!(container_state, LoginState::Expired | LoginState::SignedOut)
        || matches!(host_state, LoginState::Expired | LoginState::SignedOut)
    {
        Some(false)
    } else if let Some(container) = &container {
        container.signed_in
    } else if !sandbox_on {
        host.as_ref().and_then(|host| host.signed_in)
    } else {
        None
    };
    let mut sentences = Vec::new();
    if let Some(sentence) = container
        .as_ref()
        .and_then(|login| login_sentence(LoginKind::Container, login, now, false))
    {
        sentences.push(sentence);
    }
    if let Some(sentence) = host
        .as_ref()
        .and_then(|login| login_sentence(LoginKind::Host, login, now, sandbox_on))
    {
        sentences.push(sentence);
    }
    let detail = (!sentences.is_empty()).then(|| sentences.join(" "));
    (signed_in, detail)
}

pub(crate) fn claude_host_problem(login: Option<&ClaudeLogin>, now: i64) -> Option<String> {
    login.and_then(|login| login_sentence(LoginKind::Host, login, now, true))
}

fn login_state(login: &ClaudeLogin, now: i64) -> LoginState {
    match login.signed_in {
        Some(false) => LoginState::SignedOut,
        Some(true) => match login.ends_at {
            Some(ends_at) if ends_at <= now => LoginState::Expired,
            _ => LoginState::Valid,
        },
        None => LoginState::Undetermined,
    }
}

fn login_sentence(
    kind: LoginKind,
    login: &ClaudeLogin,
    now: i64,
    host_parenthetical: bool,
) -> Option<String> {
    match login_state(login, now) {
        LoginState::Expired => Some(match kind {
            LoginKind::Container => {
                "Sandbox login expired. Run `claude auth login` inside an Ajax container."
                    .to_string()
            }
            LoginKind::Host if host_parenthetical => {
                "Host login (used when a task's sandbox is off) expired. Run `claude auth login` on the host."
                    .to_string()
            }
            LoginKind::Host => "Host login expired. Run `claude auth login` on the host.".to_string(),
        }),
        LoginState::SignedOut => Some(match kind {
            LoginKind::Container => {
                "Sandbox login is signed out. Run `claude auth login` inside an Ajax container."
                    .to_string()
            }
            LoginKind::Host if host_parenthetical => {
                "Host login (used when a task's sandbox is off) is signed out. Run `claude auth login` on the host."
                    .to_string()
            }
            LoginKind::Host => "Run `claude auth login` on the host".to_string(),
        }),
        LoginState::Valid => {
            let ends_at = login.ends_at?;
            let remaining = ends_at.checked_sub(now)?;
            if remaining <= 0 || remaining > WEEK_SECONDS {
                return None;
            }
            let days = remaining.checked_add(DAY_SECONDS.checked_sub(1)?)? / DAY_SECONDS;
            Some(match kind {
                LoginKind::Container => format!(
                    "Sandbox login ends in {} {}. Run `claude auth login` inside an Ajax container.",
                    days,
                    if days == 1 { "day" } else { "days" }
                ),
                LoginKind::Host => format!(
                    "Host login ends in {} {}. Run `claude auth login` on the host.",
                    days,
                    if days == 1 { "day" } else { "days" }
                ),
            })
        }
        LoginState::Undetermined => None,
    }
}

fn parse_login_expires_at(value: &str) -> Option<i64> {
    let year: i64 = value.get(0..4)?.parse().ok()?;
    let month: i64 = value.get(5..7)?.parse().ok()?;
    let day: i64 = value.get(8..10)?.parse().ok()?;
    let hour: i64 = value.get(11..13)?.parse().ok()?;
    let minute: i64 = value.get(14..16)?.parse().ok()?;
    let second: i64 = value.get(17..19)?.parse().ok()?;
    if value.get(4..5)? != "-" || value.get(7..8)? != "-" {
        return None;
    }
    if value.get(10..11)? != "T" || value.get(13..14)? != ":" || value.get(16..17)? != ":" {
        return None;
    }
    let rest = value.get(19..)?;
    let rest = if let Some(fraction) = rest.strip_prefix('.') {
        let (digits, tail) = fraction.split_once('Z')?;
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        if !tail.is_empty() {
            return None;
        }
        "Z"
    } else {
        rest
    };
    if rest != "Z" {
        return None;
    }
    if !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    days.checked_mul(86_400)?
        .checked_add(hour.checked_mul(3_600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    let shifted_year = if month <= 2 {
        year.checked_sub(1)?
    } else {
        year
    };
    let era = if shifted_year >= 0 {
        shifted_year
    } else {
        shifted_year.checked_sub(399)?
    }
    .checked_div(400)?;
    let year_of_era = shifted_year.checked_sub(era.checked_mul(400)?)?;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era.checked_mul(146_097)?
        .checked_add(day_of_era)?
        .checked_sub(719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(stdout: &str) -> ClaudeLogin {
        parse_claude_login(stdout).expect("parse login")
    }

    #[test]
    fn parse_login_expires_at_known_value() {
        assert_eq!(
            parse_login_expires_at("2027-01-01T18:54:07.399Z"),
            Some(1798829647)
        );
        assert_eq!(
            parse_login_expires_at("2027-01-01T18:54:07Z"),
            Some(1798829647)
        );
        assert_eq!(parse_login_expires_at("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_login_expires_at("2024-02-29T00:00:00Z"),
            Some(1709164800)
        );
    }

    #[test]
    fn malformed_dates_are_rejected() {
        for value in [
            "",
            "2027-01-01",
            "2027-01-01T18:54:07",
            "2027-01-01T18:54:07.399",
            "2027-01-01T18:54:07.399+00:00",
            "2027-13-01T00:00:00Z",
            "2027-02-29T00:00:00Z",
            "2027-01-32T00:00:00Z",
            "2027-01-01T24:00:00Z",
            "2027-01-01T00:60:00Z",
            "2027-01-01T00:00:60Z",
            "2027/01/01T00:00:00Z",
            "2027-01-01 00:00:00Z",
            "abcd-01-01T00:00:00Z",
            "2027-01-01T00:00:00.Z",
            "2027-01-01T00:00:00.abcZ",
            "2027-01-01T00:00:00Zjunk",
            "2027-01-01T00:00:00.1Zextra",
        ] {
            assert_eq!(parse_login_expires_at(value), None, "{value}");
        }
    }

    #[test]
    fn parse_claude_login_keeps_logged_in_without_expiry() {
        assert_eq!(
            login(r#"{"loggedIn":true}"#),
            ClaudeLogin {
                signed_in: Some(true),
                ends_at: None
            }
        );
        assert_eq!(
            login(r#"{"loggedIn":true,"loginExpiresAt":"not a date"}"#),
            ClaudeLogin {
                signed_in: Some(true),
                ends_at: None
            }
        );
        assert_eq!(parse_claude_login(r#"{"loggedIn":"yes"}"#), None);
        assert_eq!(parse_claude_login("garbage"), None);
    }

    #[test]
    fn logged_in_true_with_past_login_expires_at_is_signed_out() {
        let now = 1_700_000_000;
        let parsed = login(r#"{"loggedIn":true,"loginExpiresAt":"2023-11-14T22:13:19Z"}"#);
        let (signed_in, detail) = combine_claude_logins(None, Some(parsed), now, false);
        assert_eq!(signed_in, Some(false));
        assert_eq!(
            detail.as_deref(),
            Some("Host login expired. Run `claude auth login` on the host.")
        );
    }

    #[test]
    fn issue_1876_expired_host_login_is_not_hidden_by_a_good_sandbox_login() {
        let now = 1_700_000_000;
        let container = login(r#"{"loggedIn":true}"#);
        let host = login(r#"{"loggedIn":true,"loginExpiresAt":"2023-11-14T22:13:19Z"}"#);
        let (signed_in, detail) = combine_claude_logins(Some(container), Some(host), now, true);
        assert_eq!(signed_in, Some(false));
        assert_eq!(
            detail.as_deref(),
            Some("Host login (used when a task's sandbox is off) expired. Run `claude auth login` on the host.")
        );
    }

    #[test]
    fn expired_container_login_is_signed_out() {
        let now = 1_700_000_000;
        let container = login(r#"{"loggedIn":true,"loginExpiresAt":"2023-11-14T22:13:19Z"}"#);
        let (signed_in, detail) = combine_claude_logins(Some(container), None, now, true);
        assert_eq!(signed_in, Some(false));
        assert_eq!(
            detail.as_deref(),
            Some("Sandbox login expired. Run `claude auth login` inside an Ajax container.")
        );
    }

    #[test]
    fn signed_out_container_and_host_join_container_first() {
        let now = 1_700_000_000;
        let (signed_in, detail) = combine_claude_logins(
            Some(login(r#"{"loggedIn":false}"#)),
            Some(login(r#"{"loggedIn":false}"#)),
            now,
            true,
        );
        assert_eq!(signed_in, Some(false));
        assert_eq!(
            detail.as_deref(),
            Some("Sandbox login is signed out. Run `claude auth login` inside an Ajax container. Host login (used when a task's sandbox is off) is signed out. Run `claude auth login` on the host.")
        );
    }

    #[test]
    fn both_fine_gives_no_detail() {
        let now = 1_700_000_000;
        let (signed_in, detail) = combine_claude_logins(
            Some(login(r#"{"loggedIn":true}"#)),
            Some(login(r#"{"loggedIn":true}"#)),
            now,
            true,
        );
        assert_eq!(signed_in, Some(true));
        assert_eq!(detail, None);
    }

    #[test]
    fn ending_within_seven_days_keeps_signed_in_with_a_warning() {
        let now = 1_700_000_000;
        let ends_in_two_days =
            login(r#"{"loggedIn":true,"loginExpiresAt":"2023-11-16T22:13:19Z"}"#);
        let (signed_in, detail) = combine_claude_logins(None, Some(ends_in_two_days), now, false);
        assert_eq!(signed_in, Some(true));
        assert_eq!(
            detail.as_deref(),
            Some("Host login ends in 2 days. Run `claude auth login` on the host.")
        );
        let ends_in_one_day = login(r#"{"loggedIn":true,"loginExpiresAt":"2023-11-15T22:13:20Z"}"#);
        let (signed_in, detail) = combine_claude_logins(Some(ends_in_one_day), None, now, true);
        assert_eq!(signed_in, Some(true));
        assert_eq!(
            detail.as_deref(),
            Some("Sandbox login ends in 1 day. Run `claude auth login` inside an Ajax container.")
        );
    }

    #[test]
    fn ending_beyond_seven_days_gives_no_detail() {
        let now = 1_700_000_000;
        let (signed_in, detail) = combine_claude_logins(
            Some(login(
                r#"{"loggedIn":true,"loginExpiresAt":"2023-11-22T22:13:20Z"}"#,
            )),
            None,
            now,
            true,
        );
        assert_eq!(signed_in, Some(true));
        assert_eq!(detail, None);
    }

    #[test]
    fn undetermined_host_leaves_a_good_container_result_alone() {
        let now = 1_700_000_000;
        let (signed_in, detail) =
            combine_claude_logins(Some(login(r#"{"loggedIn":true}"#)), None, now, true);
        assert_eq!(signed_in, Some(true));
        assert_eq!(detail, None);
    }

    #[test]
    fn sandbox_off_plain_signed_out_keeps_the_existing_detail() {
        let now = 1_700_000_000;
        let (signed_in, detail) =
            combine_claude_logins(None, Some(login(r#"{"loggedIn":false}"#)), now, false);
        assert_eq!(signed_in, Some(false));
        assert_eq!(
            detail.as_deref(),
            Some("Run `claude auth login` on the host")
        );
    }

    #[test]
    fn undetermined_container_is_not_reported_signed_in_by_a_good_host() {
        let now = 1_700_000_000;
        let (signed_in, detail) =
            combine_claude_logins(None, Some(login(r#"{"loggedIn":true}"#)), now, true);
        assert_eq!(signed_in, None);
        assert_eq!(detail, None);
    }
}
