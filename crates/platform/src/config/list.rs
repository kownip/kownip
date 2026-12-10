use std::collections::HashMap;

use super::{Error, Resolved, Setting};
use crate::secrets::Secret;

/// The settings list, as the crates below the top one see it: moss hands it to
/// them, so a change to a setting does not rebuild them.
pub trait Settings: Send + Sync {
    /// Every setting, in display order.
    fn all(&self) -> &[Setting];
    /// The setting with this environment variable or dotted registry name.
    fn find(&self, key_or_name: &str) -> Option<&Setting> {
        self.all()
            .iter()
            .find(|s| s.key == key_or_name || s.name == key_or_name)
    }
    /// Every setting with the value in effect: a value in `stored` beats the
    /// environment, which beats the default. `env` reads a variable.
    fn resolve(
        &self,
        stored: &HashMap<String, String>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Vec<Resolved>, Error>;
    /// The environment, key file or built-in value of a secret.
    fn secret(&self, key: &str) -> Secret;
}
