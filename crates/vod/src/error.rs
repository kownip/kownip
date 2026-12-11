//! The crate's error: a text, its causes and an optional typed payload. The text
//! ends up in response bodies.
//!
//! * [`Error::new`] makes a distinct identity at every call; a `sentinel!` is compared
//!   by it.
//! * [`Error::wrap`] takes the whole text; the cause stays reachable through [`Error::is`].
//! * [`Error::value`] attaches a typed payload; read it back with [`Error::downcast_ref`].

use std::any::Any;
use std::fmt;
use std::sync::Arc;

#[derive(Clone)]
pub struct Error(Arc<Inner>);

struct Inner {
    msg: String,
    wrapped: Vec<Error>,
    value: Option<Box<dyn Any + Send + Sync>>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// A new error; every call is a distinct identity.
    pub fn new(msg: impl Into<String>) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            wrapped: Vec::new(),
            value: None,
        }))
    }

    /// [`Error::new`] over bytes; invalid UTF-8 is replaced.
    pub fn new_bytes(msg: impl Into<Vec<u8>>) -> Error {
        Error::new(String::from_utf8_lossy(&msg.into()))
    }

    /// `msg` is the whole text; `cause` stays reachable through [`Error::is`].
    pub fn wrap(msg: impl Into<String>, cause: &Error) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            wrapped: vec![cause.clone()],
            value: None,
        }))
    }

    /// [`Error::wrap`] with several causes.
    pub fn wrap_all(msg: impl Into<String>, causes: &[Error]) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            wrapped: causes.to_vec(),
            value: None,
        }))
    }

    /// An error with a typed payload, see [`Error::downcast_ref`].
    pub fn value<T: Any + Send + Sync>(msg: impl Into<String>, v: T) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            wrapped: Vec::new(),
            value: Some(Box::new(v)),
        }))
    }

    /// Like [`Error::value`] but also wrapping a cause (`Unwrap` of a custom type).
    pub fn value_wrap<T: Any + Send + Sync>(msg: impl Into<String>, v: T, cause: &Error) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            wrapped: vec![cause.clone()],
            value: Some(Box::new(v)),
        }))
    }

    /// Whether two errors are the same error value, without unwrapping.
    pub fn same(&self, other: &Error) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Whether `target` is this error or one of its causes.
    pub fn is(&self, target: &Error) -> bool {
        if Arc::ptr_eq(&self.0, &target.0) {
            return true;
        }
        self.0.wrapped.iter().any(|w| w.is(target))
    }

    /// The payload attached directly to this error, without inspecting causes.
    pub fn direct_value<T: Any>(&self) -> Option<&T> {
        self.0.value.as_ref()?.downcast_ref::<T>()
    }

    /// The payload of this error or of one of its causes.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        if let Some(v) = &self.0.value {
            if let Some(t) = v.downcast_ref::<T>() {
                return Some(t);
            }
        }
        self.0.wrapped.iter().find_map(|w| w.downcast_ref::<T>())
    }

    /// The first cause.
    pub fn unwrap_one(&self) -> Option<&Error> {
        self.0.wrapped.first()
    }

    /// The message, as [`fmt::Display`] writes it.
    pub fn message(&self) -> &str {
        &self.0.msg
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.msg)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.0.msg)
    }
}

impl std::error::Error for Error {}

/// Declare a package-level sentinel error: `sentinel!(pub ERR_X, "text");`.
#[macro_export]
macro_rules! sentinel {
    ($(#[$m:meta])* $vis:vis $name:ident, $msg:expr) => {
        $(#[$m])*
        $vis static $name: std::sync::LazyLock<$crate::error::Error> =
            std::sync::LazyLock::new(|| $crate::error::Error::new($msg));
    };
}

/// `Error::new` with a format string.
#[macro_export]
macro_rules! errorf {
    ($($arg:tt)*) => { $crate::error::Error::new(format!($($arg)*)) };
}

/// `errorf_w!(cause; "fmt {}", args)`: [`Error::wrap`] with a format string,
/// which must contain the text of the cause.
#[macro_export]
macro_rules! errorf_w {
    ($cause:expr; $($arg:tt)*) => { $crate::error::Error::wrap(format!($($arg)*), &$cause) };
}

sentinel!(
    /// `io.EOF`.
    pub EOF, "EOF"
);
sentinel!(
    /// `io.ErrUnexpectedEOF`.
    pub ERR_UNEXPECTED_EOF, "unexpected EOF"
);
sentinel!(
    /// `io.ErrShortBuffer`.
    pub ERR_SHORT_BUFFER, "short buffer"
);
sentinel!(
    /// `os.ErrNotExist`.
    pub ERR_NOT_EXIST, "file does not exist"
);
sentinel!(
    /// `os.ErrPermission`.
    pub ERR_PERMISSION, "permission denied"
);
sentinel!(
    pub CONTEXT_CANCELED, "context canceled"
);
sentinel!(
    /// `context.DeadlineExceeded`.
    pub DEADLINE_EXCEEDED, "context deadline exceeded"
);
sentinel!(
    /// `os.ErrClosed`.
    pub ERR_CLOSED, "file already closed"
);
sentinel!(
    /// `io.ErrClosedPipe`.
    pub ERR_CLOSED_PIPE, "io: read/write on closed pipe"
);
sentinel!(
    /// `sql.ErrNoRows`.
    pub ERR_NO_ROWS, "sql: no rows in result set"
);

impl Error {
    /// Keeps the text and the kind: "not found" is [`ERR_NOT_EXIST`] and "no
    /// permission" is [`ERR_PERMISSION`] for [`Error::is`].
    pub fn from_io(e: &std::io::Error) -> Error {
        use std::io::ErrorKind;
        let text = e.to_string();
        match e.kind() {
            ErrorKind::NotFound => Error::wrap(text, &ERR_NOT_EXIST),
            ErrorKind::PermissionDenied => Error::wrap(text, &ERR_PERMISSION),
            ErrorKind::UnexpectedEof => ERR_UNEXPECTED_EOF.clone(),
            _ => Error::new(text),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::from_io(&e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_io_keeps_the_kind() {
        use rustix::io::Errno;
        let error = |errno: Errno| Error::from_io(&errno.into());
        assert!(error(Errno::NOENT).is(&ERR_NOT_EXIST));
        assert!(error(Errno::ACCESS).is(&ERR_PERMISSION));
        assert!(error(Errno::PERM).is(&ERR_PERMISSION));
        let other = error(Errno::IO);
        assert!(!other.is(&ERR_NOT_EXIST) && !other.is(&ERR_PERMISSION));
        let eof = std::io::ErrorKind::UnexpectedEof.into();
        assert!(Error::from_io(&eof).is(&ERR_UNEXPECTED_EOF));
    }
}
