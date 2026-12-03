//! Per-task JPEG frame ring for MCP tool result thumbnails.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{actions::page_jpeg, BrowserHub};

const FRAME_RING_CAP: usize = 50;

#[derive(Default)]
struct HandleFrames {
    order: VecDeque<u64>,
    data: HashMap<u64, Vec<u8>>,
}

impl HandleFrames {
    fn insert(&mut self, id: u64, jpeg: Vec<u8>) {
        while self.order.len() >= FRAME_RING_CAP {
            if let Some(old) = self.order.pop_front() {
                self.data.remove(&old);
            }
        }
        self.order.push_back(id);
        self.data.insert(id, jpeg);
    }

    fn get(&self, id: u64) -> Option<&Vec<u8>> {
        self.data.get(&id)
    }

    fn latest(&self) -> Option<(u64, &Vec<u8>)> {
        let id = *self.order.back()?;
        let bytes = self.data.get(&id)?;
        Some((id, bytes))
    }

    #[cfg(test)]
    fn count(&self) -> usize {
        self.order.len()
    }
}

pub(crate) struct FrameStore {
    pub next_id: AtomicU64,
    rings: tokio::sync::Mutex<HashMap<String, HandleFrames>>,
}

impl Default for FrameStore {
    fn default() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            rings: tokio::sync::Mutex::new(HashMap::new()),
        }
    }
}

impl FrameStore {
    async fn store_async(&self, handle: &str, jpeg: Vec<u8>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut rings = self.rings.lock().await;
        rings
            .entry(handle.to_string())
            .or_default()
            .insert(id, jpeg);
        id
    }

    async fn get(&self, handle: &str, id: u64) -> Option<Vec<u8>> {
        let rings = self.rings.lock().await;
        rings.get(handle)?.get(id).cloned()
    }

    async fn latest(&self, handle: &str) -> Option<(u64, Vec<u8>)> {
        let rings = self.rings.lock().await;
        let ring = rings.get(handle)?;
        let (id, bytes) = ring.latest()?;
        Some((id, bytes.clone()))
    }

    #[cfg(test)]
    fn insert_raw(&self, handle: &str, jpeg: Vec<u8>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = self.rings.try_lock() {
            guard
                .entry(handle.to_string())
                .or_default()
                .insert(id, jpeg);
        }
        id
    }

    #[cfg(test)]
    fn len(&self, handle: &str) -> usize {
        self.rings
            .try_lock()
            .ok()
            .and_then(|rings| rings.get(handle).map(HandleFrames::count))
            .unwrap_or(0)
    }

    #[cfg(test)]
    fn contains(&self, handle: &str, id: u64) -> bool {
        self.rings
            .try_lock()
            .ok()
            .and_then(|rings| rings.get(handle).map(|ring| ring.get(id).is_some()))
            .unwrap_or(false)
    }
}

impl BrowserHub {
    pub async fn capture_frame(&self, handle: &str) -> Option<u64> {
        let page = self.active_page_without_create(handle).await?;
        let jpeg = page_jpeg(&page, 50).await.ok()?;
        Some(self.inner.frames.store_async(handle, jpeg).await)
    }

    pub async fn frame(&self, handle: &str, id: u64) -> Option<Vec<u8>> {
        self.inner.frames.get(handle, id).await
    }

    pub async fn latest_frame(&self, handle: &str) -> Option<(u64, Vec<u8>)> {
        self.inner.frames.latest(handle).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_evicts_oldest_at_51() {
        let store = FrameStore::default();
        let handle = "task-a";
        let mut first = 0u64;
        for i in 0..51 {
            let id = store.insert_raw(handle, vec![u8::try_from(i).unwrap_or(0)]);
            if i == 0 {
                first = id;
            }
        }
        assert_eq!(store.len(handle), 50);
        assert!(!store.contains(handle, first));
        assert!(store.contains(handle, first + 50));
    }
}
