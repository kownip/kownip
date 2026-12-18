//! The passwords of a post: from the NZB's `<meta type="password">`, and from a
//! `name{{password}}` file name (the convention SABnzbd and the indexers use).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::nzb::Nzb;

/// Passwords tried for one post. Each one costs a key derivation.
const MAX_PASSWORDS: usize = 8;
/// Longest password kept, in bytes.
const MAX_LEN: usize = 1024;

/// The passwords to try on a post's archives, best first. `Debug` never prints them;
/// `Serialize` does, for the engine's own job file and the sealed database column.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Passwords(Vec<String>);

impl fmt::Debug for Passwords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Passwords({})", self.0.len())
    }
}

impl Passwords {
    /// The passwords `nzb` carries in its head.
    #[must_use]
    pub fn of_nzb(nzb: &Nzb) -> Self {
        let mut out = Self::default();
        for value in nzb.meta("password") {
            out.push(value);
        }
        out
    }

    /// Adds `password` last, unless it is empty, too long, known, or one too many.
    pub fn push(&mut self, password: &str) {
        if !password.is_empty()
            && password.len() <= MAX_LEN
            && self.0.len() < MAX_PASSWORDS
            && !self.0.iter().any(|p| p == password)
        {
            self.0.push(password.to_owned());
        }
    }

    /// These passwords, then those of `others` that are new.
    #[must_use]
    pub fn and(mut self, others: &Self) -> Self {
        for password in &others.0 {
            self.push(password);
        }
        self
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The passwords themselves. Never put one in a log, an error or an API answer.
    pub fn reveal(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

/// Splits `name{{password}}` into the name without the password and the password:
/// `Post{{secret}}.nzb` is `Post.nzb` and `secret`. A name without one stays as it is.
#[must_use]
pub fn split_name(name: &str) -> (String, Option<String>) {
    let Some((head, rest)) = name.split_once("{{") else {
        return (name.to_owned(), None);
    };
    // The last `}}`, with the brace that may end the password itself.
    let Some((password, tail)) = rest.rsplit_once("}}") else {
        return (name.to_owned(), None);
    };
    let clean = format!("{}{}", head.trim_end(), tail.trim_end());
    let clean = if clean.is_empty() || clean.starts_with('.') {
        format!("Unnamed post{clean}")
    } else {
        clean
    };
    (clean, Some(password.to_owned()).filter(|p| !p.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_split_off_a_name() {
        for (name, clean, password) in [
            ("Post{{secret}}.nzb", "Post.nzb", Some("secret")),
            ("Post {{se cret}}", "Post", Some("se cret")),
            ("Post{{a}}b}}", "Post", Some("a}}b")),
            ("Post{{}}", "Post", None),
            ("{{secret}}.nzb", "Unnamed post.nzb", Some("secret")),
            ("Post{{open", "Post{{open", None),
            ("Post", "Post", None),
        ] {
            let (got, found) = split_name(name);
            assert_eq!(got, clean, "{name}");
            assert_eq!(found.as_deref(), password, "{name}");
        }
    }

    #[test]
    fn passwords_keep_their_order_once_each_and_never_print() {
        let nzb = Nzb {
            meta: [("password", "one"), ("title", "no"), ("password", "two")]
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .to_vec(),
            files: Vec::new(),
        };
        let mut named = Passwords::default();
        for p in ["two", "", "three"] {
            named.push(p);
        }
        let all = Passwords::of_nzb(&nzb).and(&named);
        assert_eq!(all.reveal().collect::<Vec<_>>(), ["one", "two", "three"]);
        assert_eq!(format!("{all:?}"), "Passwords(3)");
        let json = serde_json::to_string(&all).unwrap();
        assert_eq!(serde_json::from_str::<Passwords>(&json).unwrap(), all);
    }
}
