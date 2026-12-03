//! Browser mode and viewport settings persistence.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserMode {
    #[default]
    Headless,
    Headed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Viewport {
    #[default]
    Mobile,
    Desktop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserSettings {
    #[serde(default)]
    pub mode: BrowserMode,
    #[serde(default)]
    pub viewport: Viewport,
}

impl BrowserSettings {
    pub async fn load(path: &Path) -> Self {
        match tokio::fs::read_to_string(path).await {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub async fn save(path: &Path, settings: &Self) -> Result<(), std::io::Error> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let text = serde_json::to_string_pretty(settings)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        tokio::fs::write(path, text).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ajax-browser-settings-{name}"))
    }

    #[test]
    fn default_is_headless_mobile() {
        let s = BrowserSettings::default();
        assert_eq!(s.mode, BrowserMode::Headless);
        assert_eq!(s.viewport, Viewport::Mobile);
    }

    #[tokio::test]
    async fn missing_file_loads_default() {
        let path = scratch("settings-missing.json");
        let _ = tokio::fs::remove_file(&path).await;
        let s = BrowserSettings::load(&path).await;
        assert_eq!(s, BrowserSettings::default());
    }

    #[tokio::test]
    async fn invalid_file_loads_default() {
        let path = scratch("settings-invalid.json");
        tokio::fs::write(&path, "not json").await.unwrap();
        let s = BrowserSettings::load(&path).await;
        assert_eq!(s, BrowserSettings::default());
        tokio::fs::remove_file(&path).await.ok();
    }

    #[tokio::test]
    async fn save_creates_parent_and_round_trips() {
        let dir = scratch("settings-roundtrip");
        let _ = tokio::fs::remove_dir_all(&dir).await;
        let path = dir.join("nested").join("browser-settings.json");
        let written = BrowserSettings {
            mode: BrowserMode::Headed,
            viewport: Viewport::Desktop,
        };
        BrowserSettings::save(&path, &written).await.unwrap();
        let loaded = BrowserSettings::load(&path).await;
        assert_eq!(loaded, written);
        let raw = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(raw.contains("\"mode\": \"headed\""));
        assert!(raw.contains("\"viewport\": \"desktop\""));
        tokio::fs::remove_dir_all(&dir).await.ok();
    }
}
