use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Map, Value};

use super::{read_file_allowed, AllowedRoots, ResolveOutcome};

fn json_rewrite(
    tree: &Path,
    rel: &str,
    f: fn(Value) -> Value,
    roots: &AllowedRoots,
) -> Result<(), String> {
    let bytes = match roots
        .resolve_for_rewrite(rel)
        .map_err(|e| format!("failed to read {rel}: {e}"))?
    {
        ResolveOutcome::Missing | ResolveOutcome::Skipped => return Ok(()),
        ResolveOutcome::Outside => {
            super::warn_outside_sandbox(rel);
            return Ok(());
        }
        ResolveOutcome::Allowed(canonical) => read_file_allowed(&canonical, rel)?,
    };
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| format!("failed to parse {rel}"))?;
    let dest = tree.join(rel);
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p).map_err(|e| format!("failed to create {rel}: {e}"))?;
    }
    fs::write(
        dest,
        serde_json::to_vec_pretty(&f(v)).map_err(|e| format!("failed to write {rel}: {e}"))?,
    )
    .map_err(|e| format!("failed to write {rel}: {e}"))
}

fn pick(map: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|k| map.get(*k).map(|v| ((*k).to_string(), v.clone())))
        .collect()
}

fn claude_settings(v: Value) -> Value {
    let Some(map) = v.as_object() else {
        return Value::Object(Map::new());
    };
    let mut out = pick(
        map,
        &[
            "model",
            "effortLevel",
            "modelSettings",
            "hooks",
            "enabledPlugins",
            "extraKnownMarketplaces",
            "skipDangerousModePermissionPrompt",
        ],
    );
    if let Some(Value::Object(p)) = map.get("permissions") {
        let mut np = Map::new();
        if let Some(m) = p.get("defaultMode") {
            np.insert("defaultMode".into(), m.clone());
        }
        out.insert("permissions".into(), Value::Object(np));
    }
    Value::Object(out)
}

fn cursor_cli(v: Value) -> Value {
    let Some(map) = v.as_object() else {
        return Value::Object(Map::new());
    };
    let mut out = pick(
        map,
        &[
            "version",
            "editor",
            "display",
            "model",
            "hasChangedDefaultModel",
            "maxMode",
            "modelParameters",
            "selectedModel",
            "exploreSubagentModel",
            "subagentModels",
            "approvalMode",
            "statusLine",
            "attribution",
        ],
    );
    out.insert(
        "permissions".into(),
        Value::Object(Map::from_iter([
            ("allow".into(), Value::Array(vec![])),
            ("deny".into(), Value::Array(vec![])),
        ])),
    );
    Value::Object(out)
}

fn pi_settings(v: Value) -> Value {
    let Some(map) = v.as_object() else {
        return Value::Object(Map::new());
    };
    Value::Object(
        map.iter()
            .filter(|(k, _)| k.as_str() != "npmCommand")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

pub(crate) fn rewrite_base(url: &str) -> String {
    let url = url.split('?').next().unwrap_or(url);
    let url = if let Some((scheme, rest)) = url.split_once("://") {
        match rest.split_once('/') {
            Some((authority, path)) => match authority.rfind('@') {
                Some(at) => format!("{scheme}://{}/{path}", &authority[at + 1..]),
                None => url.to_string(),
            },
            None => match rest.rfind('@') {
                Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
                None => url.to_string(),
            },
        }
    } else {
        url.to_string()
    };
    const RULES: &[(&str, &str)] = &[
        ("http://127.0.0.1", "http://host.docker.internal"),
        ("https://127.0.0.1", "https://host.docker.internal"),
        ("http://localhost", "http://host.docker.internal"),
        ("https://localhost", "https://host.docker.internal"),
    ];
    for (prefix, replacement) in RULES {
        if let Some(rest) = url.strip_prefix(prefix) {
            if rest.is_empty() || rest.starts_with(':') || rest.starts_with('/') {
                return format!("{replacement}{rest}");
            }
        }
    }
    url.to_string()
}

fn sanitize_provider(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.remove("headers");
            for (key, value) in map.iter_mut() {
                match key.as_str() {
                    "apiKey" => {
                        *value = Value::String("ajax-sandbox-local-placeholder".into());
                    }
                    "baseUrl" => {
                        if let Value::String(url) = value {
                            *url = rewrite_base(url);
                        }
                    }
                    _ => sanitize_provider(value),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(sanitize_provider),
        _ => {}
    }
}

fn pi_models(v: Value) -> Value {
    let Some(mut root) = v.as_object().cloned() else {
        return Value::Object(Map::new());
    };
    if let Some(Value::Object(ps)) = root.remove("providers") {
        let filtered = ps
            .into_iter()
            .map(|(n, mut p)| {
                sanitize_provider(&mut p);
                (n, p)
            })
            .collect();
        root.insert("providers".into(), Value::Object(filtered));
    }
    Value::Object(root)
}

fn codex_toml(tree: &Path, roots: &AllowedRoots) -> Result<(), String> {
    let rel = ".codex/config.toml";
    let text = match roots
        .resolve_for_rewrite(rel)
        .map_err(|e| format!("failed to read {rel}: {e}"))?
    {
        ResolveOutcome::Missing | ResolveOutcome::Skipped => return Ok(()),
        ResolveOutcome::Outside => {
            super::warn_outside_sandbox(rel);
            return Ok(());
        }
        ResolveOutcome::Allowed(canonical) => {
            let bytes = read_file_allowed(&canonical, rel)?;
            String::from_utf8(bytes).map_err(|e| format!("failed to read {rel}: {e}"))?
        }
    };
    let v: toml::Value = toml::from_str(&text).map_err(|_| format!("failed to parse {rel}"))?;
    let table = v
        .as_table()
        .ok_or_else(|| format!("failed to parse {rel}"))?;
    let keys = [
        "model",
        "model_reasoning_effort",
        "personality",
        "approval_policy",
        "sandbox_mode",
        "projects",
        "features",
        "notice",
        "tui",
        "hooks",
    ];
    let out: toml::map::Map<String, toml::Value> = keys
        .iter()
        .filter_map(|k| table.get(*k).map(|v| ((*k).to_string(), v.clone())))
        .collect();
    let dest = tree.join(rel);
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p).map_err(|e| format!("failed to create {rel}: {e}"))?;
    }
    fs::write(
        dest,
        toml::to_string_pretty(&toml::Value::Table(out))
            .map_err(|e| format!("failed to write {rel}: {e}"))?,
    )
    .map_err(|e| format!("failed to write {rel}: {e}"))
}

pub(crate) fn strip_git_env(cmd: &mut Command) {
    for (k, _) in std::env::vars_os() {
        let s = k.to_string_lossy();
        if s.starts_with("GIT_") || s == "XDG_CONFIG_HOME" {
            cmd.env_remove(k);
        }
    }
}

fn git_identity(home: &Path, tree: &Path) -> Result<(), String> {
    let path: PathBuf = tree.join(".ajax-gitconfig");
    let mut wrote = false;
    for key in ["user.name", "user.email"] {
        let mut cmd = Command::new("git");
        cmd.args(["config", "--global", "--includes", "--get", key])
            .env("HOME", home);
        strip_git_env(&mut cmd);
        let out = cmd
            .output()
            .map_err(|e| format!("failed to read git config {key}: {e}"))?;
        if out.status.success() {
            let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !value.is_empty() {
                let st = Command::new("git")
                    .args(["config", "--file"])
                    .arg(&path)
                    .args([key, &value])
                    .status()
                    .map_err(|e| format!("failed to write .ajax-gitconfig: {e}"))?;
                if !st.success() {
                    return Err("failed to write .ajax-gitconfig".into());
                }
                wrote = true;
            }
        } else if out.status.code() != Some(1) {
            return Err(format!("failed to read git config {key}"));
        }
    }
    if wrote {
        let st = Command::new("git")
            .args(["config", "--file"])
            .arg(&path)
            .args(["diff.renameLimit", "6000"])
            .status()
            .map_err(|e| format!("failed to write .ajax-gitconfig: {e}"))?;
        if !st.success() {
            return Err("failed to write .ajax-gitconfig".into());
        }
    }
    Ok(())
}

pub(crate) fn fill_rewrites(home: &Path, tree: &Path, roots: &AllowedRoots) -> Result<(), String> {
    json_rewrite(tree, ".claude/settings.json", claude_settings, roots)?;
    json_rewrite(tree, ".cursor/cli-config.json", cursor_cli, roots)?;
    json_rewrite(tree, ".pi/agent/settings.json", pi_settings, roots)?;
    json_rewrite(tree, ".pi/agent/models.json", pi_models, roots)?;
    codex_toml(tree, roots)?;
    git_identity(home, tree)
}
