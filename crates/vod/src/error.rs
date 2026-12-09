//! A Go-shaped error value.
//!
//! The Go code builds errors with `errors.New` (package-level sentinels compared
//! by identity), wraps them with `fmt.Errorf("...: %w", err)` and tests them with
//! `errors.Is` / `errors.As`. The same shape is kept here so that the port of
//! each package reads like the Go and so that error strings, which end up in
//! response bodies, are byte-identical.
//!
//! * [`Error::new`] is `errors.New`: every call is a distinct identity.
//! * [`Error::wrap`] is `fmt.Errorf("%s: %w", ...)`: the message is supplied
//!   already formatted, the cause stays reachable through [`Error::is`].
//! * [`Error::value`] attaches a typed payload (Go's `errors.As` on a concrete
//!   type); read it back with [`Error::downcast_ref`].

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
    /// `errors.New(msg)`.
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

    /// `fmt.Errorf(msg)` with one `%w` operand: `msg` is the fully formatted text.
    pub fn wrap(msg: impl Into<String>, cause: &Error) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            wrapped: vec![cause.clone()],
            value: None,
        }))
    }

    /// `fmt.Errorf` with several `%w` operands, or `errors.Join` when given the
    /// joined text.
    pub fn wrap_all(msg: impl Into<String>, causes: &[Error]) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            wrapped: causes.to_vec(),
            value: None,
        }))
    }

    /// An error carrying a typed payload for `errors.As`.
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

    /// `errors.Is(self, target)`.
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

    /// `errors.As` for a payload type.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        if let Some(v) = &self.0.value {
            if let Some(t) = v.downcast_ref::<T>() {
                return Some(t);
            }
        }
        self.0.wrapped.iter().find_map(|w| w.downcast_ref::<T>())
    }

    /// `errors.Unwrap` (first wrapped error).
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

/// `fmt.Errorf("...")` without `%w`.
#[macro_export]
macro_rules! errorf {
    ($($arg:tt)*) => { $crate::error::Error::new(format!($($arg)*)) };
}

/// `fmt.Errorf("... %w ...", ..., cause)`: `errorf_w!(cause; "fmt {}", args)`.
/// The formatted message is built by the caller (it contains the cause text).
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
    /// `context.Canceled`.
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
