// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/testkit/src/lib.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Test support: a loopback NNTP server and a deterministic yEnc corpus. Compiled for
//! tests only.

mod corpus;
mod server;

pub(crate) use corpus::{encode, post, Article, Corpus};
pub(crate) use server::{Impairment, LoopbackServer};

use std::sync::Arc;
use std::time::Duration;

use crate::usenet::layout::{Layout, Segment};
use crate::usenet::nntp::{Client, ClientOptions, NoMetrics, Provider, Secret};

/// A client over plain-TCP `servers`, tried in order, each allowing `max_connections`
/// with 4 pipelined requests per connection.
pub(crate) fn client(servers: &[&LoopbackServer], max_connections: usize) -> Arc<Client> {
    client_timed(servers, max_connections, Duration::from_secs(5))
}

pub(crate) fn client_timed(
    servers: &[&LoopbackServer],
    max_connections: usize,
    timeout: Duration,
) -> Arc<Client> {
    let providers = servers.iter().zip(0..).map(|(server, priority)| Provider {
        key: format!("p{priority}"),
        host: "127.0.0.1".to_owned(),
        port: server.addr().port(),
        tls: false,
        user: String::new(),
        secret: Secret::default(),
        max_connections,
        min_connections: 0,
        priority,
        backup: false,
    });
    let options = ClientOptions {
        pipeline_depth: 4,
        timeout,
        idle_timeout: Duration::from_secs(5),
    };
    Arc::new(Client::new(providers, options, Arc::new(NoMetrics)).expect("valid providers"))
}

/// The exact layout of `articles` posting `len` bytes in `article_size` parts.
pub(crate) fn layout(articles: &[Article], len: usize, article_size: usize) -> Arc<Layout> {
    let segments = articles
        .iter()
        .enumerate()
        .map(|(i, article)| Segment {
            message_id: article.message_id.clone(),
            size: (len - i * article_size).min(article_size) as u64,
            begin: Some((i * article_size) as u64),
            alternates: Vec::new(),
        })
        .collect();
    Arc::new(Layout::new(segments).expect("non-empty articles"))
}
