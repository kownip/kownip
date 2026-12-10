//! What every way in shares: the access keys ([`keys`]), the one tree of the
//! catalog that other apps see ([`tree`], with its file-system view
//! [`tree::fs`]), and the byte server ([`bytes`]).

pub mod bytes;
pub mod keys;
pub mod tree;
