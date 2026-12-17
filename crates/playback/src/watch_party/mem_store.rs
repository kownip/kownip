//! An in-memory [`RoomStore`] for tests that run on paused time.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;

use super::room::SavedRoom;
use super::store::{RoomStore, StoreError};
use moss_platform::timestamp::Timestamp;

/// Keeps saved rooms in a map and enforces one room per user, as the real
/// store does.
#[derive(Default)]
pub struct MemStore {
    rooms: Mutex<HashMap<String, SavedRoom>>,
}

#[async_trait]
impl RoomStore for MemStore {
    async fn save(&self, room: &SavedRoom) -> Result<(), StoreError> {
        let mut rooms = self.rooms.lock().expect("lock");
        for m in &room.members {
            let taken = rooms
                .values()
                .any(|r| r.id != room.id && r.members.iter().any(|o| o.user_id == m.user_id));
            if taken {
                return Err(StoreError::UserInAnotherRoom(m.user_id.clone()));
            }
        }
        rooms.insert(room.id.clone(), room.clone());
        Ok(())
    }

    async fn touch(&self, id: &str, last_active_at: Timestamp) -> Result<(), StoreError> {
        if let Some(r) = self.rooms.lock().expect("lock").get_mut(id) {
            r.last_active_at = last_active_at;
        }
        Ok(())
    }

    async fn delete(&self, id: &str) -> Result<(), StoreError> {
        self.rooms.lock().expect("lock").remove(id);
        Ok(())
    }

    async fn load_all(&self) -> Result<Vec<SavedRoom>, StoreError> {
        let mut all: Vec<SavedRoom> = self.rooms.lock().expect("lock").values().cloned().collect();
        all.sort_by(|a, b| (a.created_at.0, &a.id).cmp(&(b.created_at.0, &b.id)));
        Ok(all)
    }

    async fn idle_since(&self, cutoff: Timestamp) -> Result<Vec<String>, StoreError> {
        let mut ids: Vec<String> = self
            .rooms
            .lock()
            .expect("lock")
            .values()
            .filter(|r| r.last_active_at < cutoff)
            .map(|r| r.id.clone())
            .collect();
        ids.sort();
        Ok(ids)
    }

    async fn room_of_user(&self, user_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .rooms
            .lock()
            .expect("lock")
            .values()
            .find(|r| r.members.iter().any(|m| m.user_id == user_id))
            .map(|r| r.id.clone()))
    }
}
