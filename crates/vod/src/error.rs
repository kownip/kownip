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
    /// The text as Rust can render it (`Display`, [`Error::message`]).
    msg: String,
    /// The exact message bytes when they are not valid UTF-8. Go strings and
    /// `*os.PathError` carry raw path bytes, and `http.Error` writes them into
    /// the response body unchanged; a Rust `String` cannot hold them, so they
    /// are kept here for [`Error::message_bytes`].
    raw: Option<Box<[u8]>>,
    wrapped: Vec<Error>,
    value: Option<Box<dyn Any + Send + Sync>>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// `errors.New(msg)`.
    pub fn new(msg: impl Into<String>) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            raw: None,
            wrapped: Vec::new(),
            value: None,
        }))
    }

    /// `errors.New` over raw bytes, for a diagnostic that quotes a path which
    /// is not valid UTF-8. [`Error::message`] returns the lossy text; response
    /// bodies are written from [`Error::message_bytes`], so they stay
    /// byte-identical to Go's `err.Error()`.
    pub fn new_bytes(msg: impl Into<Vec<u8>>) -> Error {
        let raw = msg.into();
        Error(Arc::new(Inner {
            msg: String::from_utf8_lossy(&raw).into_owned(),
            raw: Some(raw.into_boxed_slice()),
            wrapped: Vec::new(),
            value: None,
        }))
    }

    /// `fmt.Errorf(msg)` with one `%w` operand: `msg` is the fully formatted text.
    pub fn wrap(msg: impl Into<String>, cause: &Error) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            raw: None,
            wrapped: vec![cause.clone()],
            value: None,
        }))
    }

    /// [`Error::wrap`] over raw message bytes (see [`Error::new_bytes`]).
    pub fn wrap_bytes(msg: impl Into<Vec<u8>>, cause: &Error) -> Error {
        let raw = msg.into();
        Error(Arc::new(Inner {
            msg: String::from_utf8_lossy(&raw).into_owned(),
            raw: Some(raw.into_boxed_slice()),
            wrapped: vec![cause.clone()],
            value: None,
        }))
    }

    /// `fmt.Errorf` with several `%w` operands, or `errors.Join` when given the
    /// joined text.
    pub fn wrap_all(msg: impl Into<String>, causes: &[Error]) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            raw: None,
            wrapped: causes.to_vec(),
            value: None,
        }))
    }

    /// An error carrying a typed payload for `errors.As`.
    pub fn value<T: Any + Send + Sync>(msg: impl Into<String>, v: T) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            raw: None,
            wrapped: Vec::new(),
            value: Some(Box::new(v)),
        }))
    }

    /// Like [`Error::value`] but also wrapping a cause (`Unwrap` of a custom type).
    pub fn value_wrap<T: Any + Send + Sync>(msg: impl Into<String>, v: T, cause: &Error) -> Error {
        Error(Arc::new(Inner {
            msg: msg.into(),
            raw: None,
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

    /// The message (what `Error()` returns in Go), as text. When the message
    /// carries non-UTF-8 bytes (a diagnostics path), invalid bytes are
    /// replaced with U+FFFD here; use [`Error::message_bytes`] for the exact
    /// bytes.
    pub fn message(&self) -> &str {
        &self.0.msg
    }

    /// The exact message bytes: Go's `err.Error()`, including the raw path
    /// bytes of an `*os.PathError` on a name that is not valid UTF-8.
    pub fn message_bytes(&self) -> &[u8] {
        match &self.0.raw {
            Some(raw) => raw,
            None => self.0.msg.as_bytes(),
        }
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
    /// Map a `std::io::Error` the way Go's `os` package reports it. The
    /// message is Go's errno text when the error carries one (see
    /// [`crate::goos`]), so a diagnostic that quotes it reads like Go's.
    pub fn from_io(e: &std::io::Error) -> Error {
        use std::io::ErrorKind;
        let text = crate::goos::io_error_text(e);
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
