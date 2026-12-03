//! Task-owned tab registry.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabId(pub String);

impl fmt::Display for TabId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TabInfo {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub active: bool,
}

#[derive(Clone, Debug)]
struct TabEntry {
    id: TabId,
    url: String,
    title: String,
}

#[derive(Default)]
struct HandleTabs {
    entries: Vec<TabEntry>,
    active: usize,
}

#[derive(Default)]
pub struct TabRegistry {
    by_handle: HashMap<String, HandleTabs>,
    owner_of_target: HashMap<String, String>,
}

impl TabRegistry {
    pub fn add(
        &mut self,
        handle: &str,
        url: String,
        title: String,
        target_id: &str,
        set_active: bool,
    ) -> TabId {
        let id = TabId(target_id.to_string());
        let tabs = self.by_handle.entry(handle.to_string()).or_default();
        tabs.entries.push(TabEntry {
            id: id.clone(),
            url,
            title,
        });
        if set_active {
            tabs.active = tabs.entries.len() - 1;
        }
        self.owner_of_target
            .insert(target_id.to_string(), handle.to_string());
        id
    }

    pub fn is_owner(&self, handle: &str, target_id: &str) -> bool {
        self.owner_of_target
            .get(target_id)
            .map(|h| h == handle)
            .unwrap_or(false)
    }

    pub fn owner_of(&self, target_id: &str) -> Option<String> {
        self.owner_of_target.get(target_id).cloned()
    }

    pub fn page_info(&self, target_id: &str) -> Option<(String, String)> {
        let handle = self.owner_of_target.get(target_id)?;
        self.by_handle
            .get(handle)?
            .entries
            .iter()
            .find(|e| e.id.0 == target_id)
            .map(|e| (e.url.clone(), e.title.clone()))
    }

    pub fn infos(&self, handle: &str) -> Vec<TabInfo> {
        let Some(tabs) = self.by_handle.get(handle) else {
            return Vec::new();
        };
        tabs.entries
            .iter()
            .enumerate()
            .map(|(i, e)| TabInfo {
                id: e.id.clone(),
                url: e.url.clone(),
                title: e.title.clone(),
                active: i == tabs.active,
            })
            .collect()
    }

    pub fn all_infos(&self) -> Vec<(String, TabInfo)> {
        let mut handles: Vec<&String> = self.by_handle.keys().collect();
        handles.sort();
        let mut out = Vec::new();
        for handle in handles {
            for info in self.infos(handle) {
                out.push((handle.clone(), info));
            }
        }
        out
    }

    pub fn remove(&mut self, handle: &str, id: &TabId) -> bool {
        let Some(tabs) = self.by_handle.get_mut(handle) else {
            return false;
        };
        let Some(pos) = tabs.entries.iter().position(|e| &e.id == id) else {
            return false;
        };
        let removed = tabs.entries.remove(pos);
        self.owner_of_target.remove(&removed.id.0);
        if tabs.entries.is_empty() {
            tabs.active = 0;
        } else if pos < tabs.active {
            tabs.active -= 1;
        } else if tabs.active >= tabs.entries.len() {
            tabs.active = tabs.entries.len() - 1;
        }
        true
    }

    pub fn set_active(&mut self, handle: &str, id: &TabId) -> bool {
        let Some(tabs) = self.by_handle.get_mut(handle) else {
            return false;
        };
        let Some(pos) = tabs.entries.iter().position(|e| &e.id == id) else {
            return false;
        };
        tabs.active = pos;
        true
    }

    pub fn set_page_info(&mut self, target_id: &str, url: String, title: String) {
        let Some(handle) = self.owner_of_target.get(target_id) else {
            return;
        };
        let Some(tabs) = self.by_handle.get_mut(handle) else {
            return;
        };
        if let Some(entry) = tabs.entries.iter_mut().find(|e| e.id.0 == target_id) {
            entry.url = url;
            if !title.is_empty() {
                entry.title = title;
            }
        }
    }

    pub fn restore_view(&mut self) -> Vec<(String, Vec<String>, usize)> {
        let mut view = Vec::new();
        let handles: Vec<String> = self.by_handle.keys().cloned().collect();
        for handle in handles {
            if let Some(tabs) = self.by_handle.remove(&handle) {
                self.owner_of_target.retain(|_, h| h != &handle);
                let urls: Vec<String> = tabs.entries.iter().map(|e| e.url.clone()).collect();
                view.push((handle, urls, tabs.active));
            }
        }
        view
    }

    pub fn persist_view(&self) -> Vec<(String, Vec<String>, usize)> {
        self.by_handle
            .iter()
            .map(|(handle, tabs)| {
                (
                    handle.clone(),
                    tabs.entries.iter().map(|e| e.url.clone()).collect(),
                    tabs.active,
                )
            })
            .collect()
    }
}

#[derive(Serialize, Deserialize)]
struct PersistedHandle {
    urls: Vec<String>,
    active: usize,
}

#[derive(Serialize, Deserialize)]
struct Persisted {
    handles: HashMap<String, PersistedHandle>,
}

pub async fn write_snapshot(
    path: &std::path::Path,
    view: &[(String, Vec<String>, usize)],
) -> Result<(), crate::BrowserError> {
    let mut handles = HashMap::new();
    for (handle, urls, active) in view {
        handles.insert(
            handle.clone(),
            PersistedHandle {
                urls: urls.clone(),
                active: *active,
            },
        );
    }
    let json = serde_json::to_string_pretty(&Persisted { handles })
        .map_err(|err| crate::BrowserError::Connect(format!("tabs snapshot: {err}")))?;
    let tmp = PathBuf::from(format!("{}.tmp-{}", path.display(), std::process::id()));
    tokio::fs::write(&tmp, json)
        .await
        .map_err(|err| crate::BrowserError::Spawn(format!("tabs snapshot write: {err}")))?;
    tokio::fs::rename(&tmp, path)
        .await
        .map_err(|err| crate::BrowserError::Spawn(format!("tabs snapshot rename: {err}")))?;
    Ok(())
}

pub async fn load_snapshot(
    path: &std::path::Path,
) -> Result<Option<Vec<(String, Vec<String>, usize)>>, crate::BrowserError> {
    let text = match tokio::fs::read_to_string(path).await {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(crate::BrowserError::Spawn(format!(
                "tabs snapshot read: {err}"
            )))
        }
    };
    let parsed: Persisted = serde_json::from_str(&text)
        .map_err(|err| crate::BrowserError::Spawn(format!("tabs snapshot parse: {err}")))?;
    let view = parsed
        .handles
        .into_iter()
        .map(|(handle, h)| (handle, h.urls, h.active))
        .collect();
    Ok(Some(view))
}

#[cfg(test)]
mod tests {
    use super::TabRegistry;

    #[test]
    fn set_page_info_updates_url_and_title() {
        let mut reg = TabRegistry::default();
        let id = reg.add("h", "http://a/".to_string(), "old".to_string(), "t1", true);

        reg.set_page_info(&id.0, "http://b/".to_string(), "new".to_string());
        let info = reg.infos("h")[0].clone();
        assert_eq!(info.url, "http://b/");
        assert_eq!(info.title, "new");

        reg.set_page_info(&id.0, "http://c/".to_string(), String::new());
        let info = reg.infos("h")[0].clone();
        assert_eq!(info.url, "http://c/");
        assert_eq!(info.title, "new");
    }

    #[test]
    fn page_info_reads_url_and_title() {
        let mut reg = TabRegistry::default();
        reg.add(
            "h",
            "http://a/".to_string(),
            "title".to_string(),
            "t1",
            true,
        );

        assert_eq!(
            reg.page_info("t1"),
            Some(("http://a/".to_string(), "title".to_string()))
        );
        assert_eq!(reg.page_info("missing"), None);
    }
}
