use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const CREATE_BUDGET_MS: u64 = 10_000;
pub const AGENT_START_BUDGET_MS: u64 = 15_000;
pub const OPEN_BUDGET_MS: u64 = 3_000;
pub const API_P95_BUDGET_MS: u64 = 2_000;

pub const STAGE_CAPACITY: usize = 50;
pub const API_CAPACITY: usize = 500;
pub const STAGE_WINDOW_MS: u64 = 30 * 60_000;
pub const API_WINDOW_MS: u64 = 5 * 60_000;
pub const API_MIN_SAMPLES: usize = 5;
pub const API_MAX_ERRORS: u64 = 3;

const API_GROUP_LIMIT: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Create,
    AgentStart,
    Open,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Stage::Create => "create",
            Stage::AgentStart => "agent_start",
            Stage::Open => "open",
        }
    }

    fn budget_ms(self) -> u64 {
        match self {
            Stage::Create => CREATE_BUDGET_MS,
            Stage::AgentStart => AGENT_START_BUDGET_MS,
            Stage::Open => OPEN_BUDGET_MS,
        }
    }
}

const ALL_STAGES: [Stage; 3] = [Stage::Create, Stage::AgentStart, Stage::Open];

#[derive(Clone)]
struct StageSample {
    handle: Option<String>,
    ms: u64,
    ok: bool,
    at_unix_ms: u64,
}

#[derive(Clone)]
struct ApiSample {
    group: String,
    ms: u64,
    status: u16,
    at_unix_ms: u64,
}

#[derive(Default)]
pub struct HealthStore {
    stages: [VecDeque<StageSample>; 3],
    api: VecDeque<ApiSample>,
}

fn push_sample<T>(queue: &mut VecDeque<T>, sample: T, capacity: usize) {
    queue.push_back(sample);
    while queue.len() > capacity {
        queue.pop_front();
    }
}

fn nearest_rank(sorted: &[u64], percent: u64) -> u64 {
    let len = sorted.len() as u64;
    let rank = percent.saturating_mul(len).saturating_add(99) / 100;
    sorted[(rank.clamp(1, len) - 1) as usize]
}

fn sample_json(sample: &StageSample) -> serde_json::Value {
    serde_json::json!({
        "handle": sample.handle,
        "ms": sample.ms,
        "ok": sample.ok,
        "at_unix_ms": sample.at_unix_ms,
    })
}

impl HealthStore {
    pub fn record_stage(
        &mut self,
        stage: Stage,
        handle: Option<&str>,
        ms: u64,
        ok: bool,
        now_unix_ms: u64,
    ) {
        push_sample(
            &mut self.stages[stage as usize],
            StageSample {
                handle: handle.map(str::to_owned),
                ms,
                ok,
                at_unix_ms: now_unix_ms,
            },
            STAGE_CAPACITY,
        );
    }

    pub fn record_api(&mut self, group: String, ms: u64, status: u16, now_unix_ms: u64) {
        push_sample(
            &mut self.api,
            ApiSample {
                group,
                ms,
                status,
                at_unix_ms: now_unix_ms,
            },
            API_CAPACITY,
        );
    }

    pub fn report(&self, now_unix_ms: u64) -> serde_json::Value {
        let stages: Vec<serde_json::Value> = ALL_STAGES
            .iter()
            .map(|&stage| self.stage_report(stage, now_unix_ms))
            .collect();
        let api = self.api_report(now_unix_ms);
        let healthy = stages
            .iter()
            .all(|stage| stage["unhealthy"].as_bool() != Some(true))
            && api
                .iter()
                .all(|group| group["unhealthy"].as_bool() != Some(true));
        serde_json::json!({
            "healthy": healthy,
            "stages": stages,
            "api": api,
        })
    }
}

impl HealthStore {
    fn stage_report(&self, stage: Stage, now_unix_ms: u64) -> serde_json::Value {
        let queue = &self.stages[stage as usize];
        let budget_ms = stage.budget_ms();
        let window_start = now_unix_ms.saturating_sub(STAGE_WINDOW_MS);
        let in_window: Vec<&StageSample> = queue
            .iter()
            .filter(|sample| sample.at_unix_ms >= window_start)
            .collect();
        let mut window_times: Vec<u64> = in_window.iter().map(|sample| sample.ms).collect();
        window_times.sort_unstable();
        let failed = in_window.iter().any(|sample| !sample.ok);
        let slow = !window_times.is_empty() && nearest_rank(&window_times, 95) > budget_ms;
        let unhealthy = failed || slow;
        let violating = in_window.iter().rev().find(|sample| {
            if failed {
                !sample.ok
            } else {
                slow && sample.ms > budget_ms
            }
        });
        let reason = violating.map(|sample| {
            let name = sample.handle.as_deref().unwrap_or("a task");
            if sample.ok {
                format!("{name} took {:.1}s", sample.ms as f64 / 1000.0)
            } else {
                format!("{name} failed")
            }
        });
        let worst = queue.iter().max_by_key(|sample| sample.ms);
        let mut times: Vec<u64> = queue.iter().map(|sample| sample.ms).collect();
        times.sort_unstable();
        serde_json::json!({
            "name": stage.name(),
            "budget_ms": budget_ms,
            "count": queue.len(),
            "last_ms": queue.back().map(|sample| sample.ms),
            "p50_ms": if times.is_empty() { None } else { Some(nearest_rank(&times, 50)) },
            "p95_ms": if times.is_empty() { None } else { Some(nearest_rank(&times, 95)) },
            "failures": queue.iter().filter(|sample| !sample.ok).count(),
            "unhealthy": unhealthy,
            "reason": reason,
            "worst": worst.map(sample_json),
        })
    }

    fn api_report(&self, now_unix_ms: u64) -> Vec<serde_json::Value> {
        let window_start = now_unix_ms.saturating_sub(API_WINDOW_MS);
        let mut groups: Vec<(&str, Vec<&ApiSample>)> = Vec::new();
        for sample in &self.api {
            if sample.at_unix_ms < window_start {
                continue;
            }
            match groups
                .iter_mut()
                .find(|(group, _)| *group == sample.group.as_str())
            {
                Some((_, samples)) => samples.push(sample),
                None => groups.push((sample.group.as_str(), vec![sample])),
            }
        }
        let mut entries: Vec<serde_json::Value> = groups
            .into_iter()
            .map(|(group, samples)| {
                let mut times: Vec<u64> = samples.iter().map(|sample| sample.ms).collect();
                times.sort_unstable();
                let p50_ms = nearest_rank(&times, 50);
                let p95_ms = nearest_rank(&times, 95);
                let errors = samples.iter().filter(|sample| sample.status >= 500).count() as u64;
                let unhealthy = (samples.len() >= API_MIN_SAMPLES && p95_ms > API_P95_BUDGET_MS)
                    || errors >= API_MAX_ERRORS;
                serde_json::json!({
                    "group": group,
                    "count": samples.len(),
                    "p50_ms": p50_ms,
                    "p95_ms": p95_ms,
                    "errors": errors,
                    "unhealthy": unhealthy,
                })
            })
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry["p95_ms"].as_u64().unwrap_or(0)));
        entries.truncate(API_GROUP_LIMIT);
        entries
    }
}

static STORE: LazyLock<Mutex<HealthStore>> = LazyLock::new(|| Mutex::new(HealthStore::default()));

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn record_stage(stage: Stage, handle: Option<&str>, elapsed: Duration, ok: bool) {
    let ms = elapsed.as_millis() as u64;
    STORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .record_stage(stage, handle, ms, ok, now_unix_ms());
    tracing::info!(
        target: "ajax_web::health",
        stage = stage.name(),
        handle,
        ms,
        ok,
        "stage timing"
    );
}

pub fn record_api(group: String, elapsed: Duration, status: u16) {
    let ms = elapsed.as_millis() as u64;
    STORE.lock().unwrap_or_else(|e| e.into_inner()).record_api(
        group.clone(),
        ms,
        status,
        now_unix_ms(),
    );
    if ms > API_P95_BUDGET_MS {
        tracing::warn!(
            target: "ajax_web::health",
            group,
            ms,
            status,
            "api latency over budget"
        );
    }
}

pub fn report() -> serde_json::Value {
    STORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .report(now_unix_ms())
}

fn api_latency_group(method: &str, path: &str, upgrade: bool) -> Option<String> {
    if !path.starts_with("/api/") || path.starts_with("/api/health") {
        return None;
    }
    let first = path[5..]
        .split('/')
        .next()
        .filter(|segment| !segment.is_empty())?;
    let mut group = format!("{method} /api/{first}");
    if upgrade {
        group.push_str(" ws");
    }
    Some(group)
}

pub async fn record_api_latency(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let upgrade = request.headers().get(axum::http::header::UPGRADE).is_some();
    let method = request.method().as_str().to_owned();
    let group = api_latency_group(&method, request.uri().path(), upgrade);
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    if let Some(group) = group {
        record_api(group, started.elapsed(), response.status().as_u16());
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000_000;

    fn stage<'a>(report: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
        report["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap()
    }

    #[test]
    fn empty_store_is_healthy_with_null_stats() {
        let report = HealthStore::default().report(NOW);
        assert_eq!(report["healthy"], true);
        let stages = report["stages"].as_array().unwrap();
        assert_eq!(stages.len(), 3);
        let names: Vec<&str> = stages
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["create", "agent_start", "open"]);
        for entry in stages {
            assert_eq!(entry["count"], 0);
            assert_eq!(entry["last_ms"], serde_json::Value::Null);
            assert_eq!(entry["p50_ms"], serde_json::Value::Null);
            assert_eq!(entry["p95_ms"], serde_json::Value::Null);
            assert_eq!(entry["failures"], 0);
            assert_eq!(entry["unhealthy"], false);
            assert_eq!(entry["reason"], serde_json::Value::Null);
            assert_eq!(entry["worst"], serde_json::Value::Null);
        }
        assert_eq!(report["api"], serde_json::json!([]));
    }

    #[test]
    fn issue_1788_worst_is_slowest_not_latest_over_budget() {
        let mut store = HealthStore::default();
        store.record_stage(Stage::Open, Some("slow-task"), 36_875, true, NOW);
        store.record_stage(Stage::Open, Some("recent-task"), 4_446, true, NOW + 1);
        let report = store.report(NOW + 1);
        let open = stage(&report, "open");
        assert_eq!(open["worst"]["ms"], 36_875);
        assert!(open["reason"].as_str().unwrap().contains("4.4s"));
    }

    #[test]
    fn create_over_budget_is_unhealthy() {
        let mut store = HealthStore::default();
        store.record_stage(Stage::Create, Some("task-1"), 10_500, true, NOW);
        let report = store.report(NOW);
        let create = stage(&report, "create");
        assert_eq!(create["unhealthy"], true);
        assert_eq!(create["reason"], "task-1 took 10.5s");
        assert_eq!(report["healthy"], false);
        assert_eq!(create["worst"]["handle"], "task-1");
        assert_eq!(create["worst"]["ms"], 10_500);
    }

    #[test]
    fn failed_open_is_unhealthy() {
        let mut store = HealthStore::default();
        store.record_stage(Stage::Open, None, 500, false, NOW);
        let report = store.report(NOW);
        let open = stage(&report, "open");
        assert_eq!(open["unhealthy"], true);
        assert_eq!(open["reason"], "a task failed");
        assert_eq!(report["healthy"], false);
        assert_eq!(open["failures"], 1);
    }

    #[test]
    fn failure_reason_wins_over_tolerated_slow_sample() {
        let mut store = HealthStore::default();
        for _ in 0..47 {
            store.record_stage(Stage::Open, Some("fast"), 100, true, NOW);
        }
        store.record_stage(Stage::Open, Some("broken"), 100, false, NOW);
        store.record_stage(Stage::Open, Some("slow"), 4_400, true, NOW + 1);
        let report = store.report(NOW + 1);
        let open = stage(&report, "open");
        assert_eq!(open["unhealthy"], true);
        assert_eq!(open["reason"], "broken failed");
    }

    #[test]
    fn old_over_budget_sample_leaves_stage_healthy() {
        let mut store = HealthStore::default();
        store.record_stage(
            Stage::Create,
            Some("old-task"),
            20_000,
            true,
            NOW - STAGE_WINDOW_MS - 1,
        );
        let report = store.report(NOW);
        let create = stage(&report, "create");
        assert_eq!(create["unhealthy"], false);
        assert_eq!(create["count"], 1);
        assert_eq!(create["p95_ms"], 20_000);
        assert_eq!(create["worst"]["ms"], 20_000);
        assert_eq!(report["healthy"], true);
    }

    #[test]
    fn stage_capacity_keeps_newest_samples() {
        let mut store = HealthStore::default();
        for index in 0..(STAGE_CAPACITY + 10) {
            store.record_stage(Stage::Create, Some("task"), index as u64, true, NOW);
        }
        let report = store.report(NOW);
        let create = stage(&report, "create");
        assert_eq!(create["count"], STAGE_CAPACITY as u64);
        assert_eq!(create["last_ms"], (STAGE_CAPACITY + 9) as u64);
    }

    #[test]
    fn stage_wrapped_capacity_keeps_newest_samples() {
        let total = 10 * STAGE_CAPACITY;
        let mut store = HealthStore::default();
        for index in 0..total {
            store.record_stage(Stage::Create, Some("task"), index as u64, true, NOW);
        }
        let report = store.report(NOW);
        let create = stage(&report, "create");
        let kept_start = (total - STAGE_CAPACITY) as u64;
        let kept_end = (total - 1) as u64;
        assert_eq!(create["count"], STAGE_CAPACITY as u64);
        assert_eq!(create["last_ms"], kept_end);
        let mut kept: Vec<u64> = (kept_start..=kept_end).collect();
        kept.sort_unstable();
        assert_eq!(create["p50_ms"], nearest_rank(&kept, 50));
        assert_eq!(create["p95_ms"], nearest_rank(&kept, 95));
    }

    #[test]
    fn api_group_over_budget_is_unhealthy() {
        let mut store = HealthStore::default();
        for _ in 0..5 {
            store.record_api("GET /api/tasks".to_owned(), 2_500, 200, NOW);
        }
        let report = store.report(NOW);
        let group = &report["api"][0];
        assert_eq!(group["group"], "GET /api/tasks");
        assert_eq!(group["count"], 5);
        assert_eq!(group["p95_ms"], 2_500);
        assert_eq!(group["unhealthy"], true);
        assert_eq!(report["healthy"], false);
    }

    #[test]
    fn api_group_below_min_samples_is_healthy() {
        let mut store = HealthStore::default();
        for _ in 0..(API_MIN_SAMPLES - 1) {
            store.record_api("GET /api/tasks".to_owned(), 2_500, 200, NOW);
        }
        let report = store.report(NOW);
        assert_eq!(report["api"][0]["unhealthy"], false);
        assert_eq!(report["healthy"], true);
    }

    #[test]
    fn api_errors_make_group_unhealthy() {
        let mut store = HealthStore::default();
        for _ in 0..3 {
            store.record_api("POST /api/actions".to_owned(), 100, 500, NOW);
        }
        let report = store.report(NOW);
        let group = &report["api"][0];
        assert_eq!(group["errors"], API_MAX_ERRORS);
        assert_eq!(group["unhealthy"], true);
        assert_eq!(report["healthy"], false);
    }

    #[test]
    fn old_api_samples_are_excluded() {
        let mut store = HealthStore::default();
        for _ in 0..5 {
            store.record_api(
                "GET /api/old".to_owned(),
                2_500,
                200,
                NOW - API_WINDOW_MS - 1,
            );
        }
        let report = store.report(NOW);
        assert_eq!(report["api"], serde_json::json!([]));
        assert_eq!(report["healthy"], true);
    }

    #[test]
    fn api_list_sorted_by_p95_desc_and_capped() {
        let mut store = HealthStore::default();
        for index in 0..10 {
            for _ in 0..6 {
                store.record_api(
                    format!("GET /api/group{index}"),
                    (index + 1) as u64 * 100,
                    200,
                    NOW,
                );
            }
        }
        let report = store.report(NOW);
        let groups = report["api"].as_array().unwrap();
        assert_eq!(groups.len(), 8);
        assert_eq!(groups[0]["group"], "GET /api/group9");
        assert_eq!(groups[0]["p95_ms"], 1_000);
        assert_eq!(groups[7]["group"], "GET /api/group2");
        let p95s: Vec<u64> = groups
            .iter()
            .map(|entry| entry["p95_ms"].as_u64().unwrap())
            .collect();
        let mut sorted = p95s.clone();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(p95s, sorted);
    }

    #[test]
    fn api_latency_group_names() {
        assert_eq!(
            api_latency_group("GET", "/api/cockpit", false).as_deref(),
            Some("GET /api/cockpit")
        );
        assert_eq!(
            api_latency_group("POST", "/api/operations/run", false).as_deref(),
            Some("POST /api/operations")
        );
        assert_eq!(
            api_latency_group("GET", "/api/tasks", true).as_deref(),
            Some("GET /api/tasks ws")
        );
        assert_eq!(api_latency_group("GET", "/api/health", false), None);
        assert_eq!(api_latency_group("GET", "/api/health/status", false), None);
        assert_eq!(api_latency_group("GET", "/app.css", false), None);
        assert_eq!(api_latency_group("GET", "/api/", false), None);
    }

    #[test]
    fn single_slow_open_among_many_stays_healthy() {
        let mut store = HealthStore::default();
        for _ in 0..48 {
            store.record_stage(Stage::Open, Some("fast"), 100, true, NOW);
        }
        for _ in 0..2 {
            store.record_stage(Stage::Open, Some("slow"), 4_400, true, NOW);
        }
        let report = store.report(NOW);
        assert_eq!(stage(&report, "open")["unhealthy"], false);
        assert_eq!(report["healthy"], true);
        store.record_stage(Stage::Open, Some("slow"), 4_400, true, NOW);
        let report = store.report(NOW);
        let open = stage(&report, "open");
        assert_eq!(open["unhealthy"], true);
        assert_eq!(open["reason"], "slow took 4.4s");
        assert_eq!(report["healthy"], false);
    }
}
