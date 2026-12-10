//! HTTP pieces every route shares: the socket peer, the client address and
//! what the listener says about a request's connection, and the time limits
//! of a connection, and the router's own pages ([`pages`]).

pub mod address;
pub mod client_addr;
pub mod idle;
pub mod origin;
pub mod pages;
pub mod peer;

/// In the extensions of a request that came over moss's own HTTPS port. The
/// listener puts it there, so no header can claim it.
#[derive(Debug, Clone, Copy)]
pub struct OverTls;

/// The address of this computer a request's connection came to.
#[derive(Debug, Clone, Copy)]
pub struct LocalAddr(pub std::net::SocketAddr);
