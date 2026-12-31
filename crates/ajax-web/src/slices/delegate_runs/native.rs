use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Native {
    pub kind: Option<String>,
    pub auto: bool,
    pub reason: String,
    pub attempts: Vec<Attempt>,
    pub review: Option<String>,
    pub retry_of: Option<String>,
    pub not_seeded: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Attempt {
    pub route: String,
    pub key: String,
    pub reason: String,
    pub detail: String,
}

impl Native {
    pub(super) fn from_routing(routing_json: &str) -> Native {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(routing_json) else {
            return Native::default();
        };
        let Some(ajax) = value.get("ajax") else {
            return Native::default();
        };
        serde_json::from_value(ajax.clone()).unwrap_or_default()
    }

    pub(super) fn store(&self, routing_json: &str) -> String {
        let mut routing: serde_json::Value =
            serde_json::from_str(routing_json).unwrap_or_else(|_| serde_json::json!({}));
        if !routing.is_object() {
            routing = serde_json::json!({});
        }
        let Ok(ajax) = serde_json::to_value(self) else {
            return routing.to_string();
        };
        if let Some(object) = routing.as_object_mut() {
            object.insert("ajax".to_string(), ajax);
        }
        routing.to_string()
    }

    pub(super) fn kind(&self) -> Option<super::work_order::Kind> {
        self.kind
            .as_deref()
            .and_then(super::work_order::Kind::parse)
    }

    pub(super) fn tried(&self) -> Vec<String> {
        self.attempts
            .iter()
            .map(|attempt| attempt.key.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_routing_on_garbage_gives_default() {
        assert_eq!(Native::from_routing("not json"), Native::default());
        assert_eq!(Native::from_routing("{}"), Native::default());
        assert_eq!(Native::from_routing(r#"{"ajax": 5}"#), Native::default());
        assert_eq!(
            Native::from_routing(r#"{"ajax": {"kind": "review", "auto": true, "reason": "local first", "retry_of": "abc"}}"#).retry_of.as_deref(),
            Some("abc")
        );
    }

    #[test]
    fn store_keeps_client_keys_and_replaces_ajax() {
        let native = Native {
            kind: Some("implement".to_string()),
            auto: true,
            reason: "local first".to_string(),
            review: None,
            retry_of: Some("parent-1".to_string()),
            not_seeded: vec!["untracked.rs".to_string()],
            ..Native::default()
        };
        let stored = native.store(r#"{"agent": "cursor", "ajax": {"kind": "old"}}"#);
        let value: serde_json::Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(value["agent"], serde_json::json!("cursor"));
        assert_eq!(value["ajax"]["kind"], serde_json::json!("implement"));
        assert_eq!(value["ajax"]["auto"], serde_json::json!(true));
        assert_eq!(value["ajax"]["retry_of"], serde_json::json!("parent-1"));
        assert_eq!(
            value["ajax"]["not_seeded"],
            serde_json::json!(["untracked.rs"])
        );
        assert_eq!(Native::from_routing(&stored), native);
    }

    #[test]
    fn kind_and_tried() {
        let native = Native {
            kind: Some("review".to_string()),
            attempts: vec![
                Attempt {
                    route: "local".to_string(),
                    key: "local".to_string(),
                    reason: "down".to_string(),
                    detail: "server down".to_string(),
                },
                Attempt {
                    route: "cursor".to_string(),
                    key: "cursor".to_string(),
                    reason: "failed".to_string(),
                    detail: "boom".to_string(),
                },
            ],
            ..Native::default()
        };
        assert_eq!(native.kind(), Some(super::super::work_order::Kind::Review));
        assert_eq!(
            native.tried(),
            vec!["local".to_string(), "cursor".to_string()]
        );
        assert_eq!(Native::default().kind(), None);
        assert!(Native::default().tried().is_empty());
    }
}
