//! The archive keys of one plan: each password's key is derived once per archive salt,
//! off the runtime.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::OnceCell;

use super::archive::encrypted_error;
use super::{Cause, PlanError};
use crate::archive::crypt::{Derived, Kdf};
use crate::archive::Error;
use crate::password::Passwords;

/// Hash rounds one plan may spend on keys. A RAR5 or 7z archive at the highest cost the
/// parsers accept takes 2^24; RAR4 takes 2^18 for each header salt. A post that asks for
/// more is made to burn the CPU.
const MAX_ROUNDS: u64 = 1 << 28;

type Slot = Arc<OnceCell<Result<Derived, Error>>>;

pub(crate) struct Keys {
    passwords: Passwords,
    derived: Mutex<HashMap<(usize, Kdf), Slot>>,
    rounds: AtomicU64,
    /// The passwords a key was derived with since [`Keys::begin`].
    used: Mutex<BTreeSet<usize>>,
    /// The passwords that opened a set, the last one at the end.
    opened: Mutex<Vec<usize>>,
    /// Ends the derivations still running when the plan is dropped.
    stop: Arc<AtomicBool>,
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Keys {
    pub fn new(passwords: &Passwords) -> Self {
        Self {
            passwords: passwords.clone(),
            derived: Mutex::default(),
            rounds: AtomicU64::new(0),
            used: Mutex::default(),
            opened: Mutex::default(),
            stop: Arc::default(),
        }
    }

    /// The passwords to try on the next set, the last one that opened a set first.
    pub fn order(&self) -> Vec<usize> {
        let last = self.opened.lock().expect("opened").last().copied();
        let all = 0..self.passwords.reveal().count();
        last.into_iter()
            .chain(all.filter(|i| Some(*i) != last))
            .collect()
    }

    /// A try to open a set starts.
    pub fn begin(&self) {
        self.used.lock().expect("used").clear();
    }

    /// The set opened with `password`. It counts only when the set needed a key.
    pub fn worked(&self, password: usize) {
        if self.used.lock().expect("used").contains(&password) {
            let mut opened = self.opened.lock().expect("opened");
            opened.retain(|&p| p != password);
            opened.push(password);
        }
    }

    /// The passwords that opened an archive.
    pub fn opened(&self) -> Passwords {
        let mut out = Passwords::default();
        for &i in self.opened.lock().expect("opened").iter() {
            if let Some(password) = self.passwords.reveal().nth(i) {
                out.push(password);
            }
        }
        out
    }

    /// The key `kdf` gives for `password`, for the archive or member `name`. Without a
    /// password, or with one the archive's check value refuses, `name` is refused.
    pub async fn derive(
        &self,
        name: &str,
        password: Option<usize>,
        kdf: &Kdf,
    ) -> Result<Derived, PlanError> {
        let Some((at, secret)) =
            password.and_then(|at| Some((at, self.passwords.reveal().nth(at)?)))
        else {
            return Err(encrypted_error(name));
        };
        self.used.lock().expect("used").insert(at);
        let slot = Arc::clone(
            self.derived
                .lock()
                .expect("derived")
                .entry((at, kdf.clone()))
                .or_default(),
        );
        let derived = slot
            .get_or_try_init(|| async {
                let cost = kdf.rounds();
                if self.rounds.fetch_add(cost, Ordering::Relaxed) + cost > MAX_ROUNDS {
                    return Err(PlanError::refused_in(
                        name,
                        "the archive asks for too much work to derive its keys",
                    ));
                }
                let (kdf, secret) = (kdf.clone(), secret.to_owned());
                let stop = Arc::clone(&self.stop);
                tokio::task::spawn_blocking(move || kdf.derive_until(&secret, &stop))
                    .await
                    .map_err(|e| PlanError::refused_in(name, e.to_string()))
            })
            .await?;
        match derived {
            Ok(derived) => Ok(derived.clone()),
            Err(Error::WrongPassword) => Err(encrypted_error(name)),
            Err(other) => Err(PlanError::refused_in(name, other.to_string()).because(Cause::Other)),
        }
    }
}
