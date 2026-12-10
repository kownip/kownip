use std::sync::{Arc, RwLock};

/// A value read on every use and replaced without tearing. The app's live
/// settings use it so a PATCH applies without a restart (handoff O22; a small
/// stand-in for `arc_swap`).
pub struct Live<T> {
    value: RwLock<Arc<T>>,
}

impl<T> Live<T> {
    /// A live value with `value` as its content.
    pub fn new(value: T) -> Live<T> {
        Live {
            value: RwLock::new(Arc::new(value)),
        }
    }

    /// The value now.
    pub fn load(&self) -> Arc<T> {
        Arc::clone(&self.value.read().expect("app: live lock"))
    }

    /// Replaces the value.
    pub fn store(&self, value: T) {
        *self.value.write().expect("app: live lock") = Arc::new(value);
    }
}
