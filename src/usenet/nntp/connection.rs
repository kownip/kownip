// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/src/connection.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_util::either::Either;

use super::article::{crc_field, field, Body, MAX_DECODED_LEN};
use super::{resolve, tls, Error, Provider, Secret};
use crate::usenet::yenc::{crc32, decode_incremental, DecodeEnd, DecoderState};

/// Socket read buffer; large enough that one TLS record batch fits per fill.
const READ_BUFFER_LEN: usize = 128 * 1024;
/// Longest header/status line accepted.
const MAX_LINE_LEN: u64 = 64 * 1024;
/// RFC 3977 caps message-ids at 250 octets.
const MAX_MESSAGE_ID_LEN: usize = 250;
/// Reply text kept on [`Error::Status`] and [`Error::AuthRejected`].
const MAX_REPLY_LEN: usize = 120;
/// Extra decode capacity so `\r\n=yend` is reached without growing the body buffer.
const DECODE_SLACK: usize = 64;
const OTHER_PART: Error = Error::Yenc("article is another part of the file");
/// Longest TCP connect to an address with another one after it; also at most half the
/// time left, so a silent address cannot use up the connect deadline.
const ADDRESS_WAIT: Duration = Duration::from_secs(5);

type Stream = Either<TcpStream, tokio_rustls::client::TlsStream<TcpStream>>;

/// Tries `addrs` in order, one at a time, until one connects by `deadline`. The last
/// address gets all the time left.
async fn connect_addresses<C, A>(
    addrs: &[std::net::SocketAddr],
    deadline: tokio::time::Instant,
    mut connect: C,
) -> Result<TcpStream, Error>
where
    C: FnMut(std::net::SocketAddr) -> A,
    A: Future<Output = io::Result<TcpStream>>,
{
    let mut last = None;
    for (i, &addr) in addrs.iter().enumerate() {
        let now = tokio::time::Instant::now();
        let Some(left) = deadline
            .checked_duration_since(now)
            .filter(|d| !d.is_zero())
        else {
            return Err(Error::Timeout);
        };
        let until = if i + 1 < addrs.len() {
            now + ADDRESS_WAIT.min(left / 2)
        } else {
            deadline
        };
        match tokio::time::timeout_at(until, connect(addr)).await {
            Ok(Ok(tcp)) => return Ok(tcp),
            Ok(Err(error)) => last = Some(Error::Io(error)),
            Err(_) => last = Some(Error::Timeout),
        }
    }
    Err(last.unwrap_or_else(|| {
        Error::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "could not resolve to any address",
        ))
    }))
}

/// Where a connect failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectStage {
    Resolve,
    Tcp,
    Tls,
    Greeting,
    Auth,
}

impl ConnectStage {
    /// Whether the server had accepted the TCP connection.
    pub(crate) const fn reached(self) -> bool {
        matches!(self, Self::Tls | Self::Greeting | Self::Auth)
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Resolve => "resolve",
            Self::Tcp => "tcp",
            Self::Tls => "tls",
            Self::Greeting => "greeting",
            Self::Auth => "auth",
        }
    }
}

/// Receives a body's decoded bytes as they arrive, as `(offset, chunk)`, for a reader
/// that cannot wait for the whole article. Nothing is copied until `wanted` is set; the
/// first chunk after that starts at offset 0 and holds everything decoded so far. A
/// retry on another provider starts again at offset 0. Bytes are sent before the
/// article's CRC is checked.
#[derive(Clone, Debug)]
pub struct Progress {
    pub tx: tokio::sync::mpsc::UnboundedSender<(usize, Vec<u8>)>,
    /// Set by the reader once it may read this body before the whole article is in.
    /// Never cleared.
    pub wanted: Arc<AtomicBool>,
}

/// How to reach and log in to one provider. Build once and share: TLS sessions are
/// resumed across connections made from the same endpoint.
#[derive(Clone)]
pub(crate) struct Endpoint {
    host: String,
    port: u16,
    tls: Option<(TlsConnector, ServerName<'static>)>,
    login: Option<(String, Secret)>,
    timeout: Duration,
}

impl Endpoint {
    /// `timeout` bounds the whole connect and login, and every later single read or
    /// write.
    pub(crate) fn new(provider: &Provider, timeout: Duration) -> Result<Self, Error> {
        Self::with_tls(provider, timeout, tls::client_config)
    }

    /// [`new`](Self::new), with TLS (when the provider uses it) configured by `config`.
    pub(super) fn with_tls(
        provider: &Provider,
        timeout: Duration,
        config: impl FnOnce() -> Result<rustls::ClientConfig, rustls::Error>,
    ) -> Result<Self, Error> {
        let host = provider.host.trim().to_owned();
        let tls = if provider.tls {
            let name =
                ServerName::try_from(host.clone()).map_err(|_| Error::InvalidArgument("host"))?;
            Some((TlsConnector::from(Arc::new(config()?)), name))
        } else {
            None
        };
        Ok(Self {
            host,
            port: provider.port,
            tls,
            login: (!provider.user.is_empty())
                .then(|| (provider.user.clone(), provider.secret.clone())),
            timeout,
        })
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    pub(crate) const fn port(&self) -> u16 {
        self.port
    }

    pub(crate) const fn timeout(&self) -> Duration {
        self.timeout
    }
}

/// One NNTP connection. BODY and STAT requests may be pipelined: queue with
/// [`send_body`](Self::send_body) / [`send_stat`](Self::send_stat),
/// [`flush`](Self::flush), then read the replies in order with
/// [`read_body`](Self::read_body) / [`read_stat`](Self::read_stat).
pub(crate) struct Connection {
    stream: BufReader<Stream>,
    line: Vec<u8>,
    write_buf: Vec<u8>,
    pending: usize,
    timeout: Duration,
}

impl Connection {
    /// Connects, reads the greeting and authenticates.
    #[cfg(test)]
    pub(crate) async fn connect(endpoint: &Endpoint) -> Result<Self, Error> {
        Self::connect_staged_until(endpoint, tokio::time::Instant::now() + endpoint.timeout)
            .await
            .map_err(|(_, error)| error)
    }

    /// [`connect_staged`](Self::connect_staged), with all of it ending by `deadline`.
    pub(crate) async fn connect_staged_until(
        endpoint: &Endpoint,
        deadline: tokio::time::Instant,
    ) -> Result<Self, (ConnectStage, Error)> {
        let mut stage = ConnectStage::Resolve;
        match tokio::time::timeout_at(deadline, Self::connect_at(endpoint, &mut stage, deadline))
            .await
        {
            Ok(result) => result.map_err(|error| (stage, error)),
            Err(_) => Err((stage, Error::Timeout)),
        }
    }

    async fn connect_at(
        endpoint: &Endpoint,
        stage: &mut ConnectStage,
        deadline: tokio::time::Instant,
    ) -> Result<Self, Error> {
        let timeout_after = endpoint.timeout;
        let started = Instant::now();
        let addrs = resolve::PROVIDERS
            .resolve(&endpoint.host, endpoint.port, resolve::system)
            .await?;
        let resolved = Instant::now();
        *stage = ConnectStage::Tcp;
        let tcp = connect_addresses(&addrs, deadline, TcpStream::connect).await?;
        let connected = Instant::now();
        let peer = tcp.peer_addr().ok();
        tcp.set_nodelay(true)?;
        SockRef::from(&tcp).set_tcp_keepalive(
            &TcpKeepalive::new()
                .with_time(Duration::from_secs(60))
                .with_interval(Duration::from_secs(5))
                .with_retries(3),
        )?;
        *stage = ConnectStage::Tls;
        let stream = match &endpoint.tls {
            None => Either::Left(tcp),
            Some((connector, name)) => Either::Right(
                timeout(timeout_after, connector.connect(name.clone(), tcp))
                    .await
                    .map_err(|_| Error::Timeout)??,
            ),
        };
        let resumed = match &stream {
            Either::Left(_) => None,
            Either::Right(tls) => {
                Some(tls.get_ref().1.handshake_kind() == Some(rustls::HandshakeKind::Resumed))
            }
        };
        let secured = Instant::now();

        let mut conn = Self {
            stream: BufReader::with_capacity(READ_BUFFER_LEN, stream),
            line: Vec::with_capacity(1024),
            write_buf: Vec::with_capacity(4096),
            pending: 0,
            timeout: timeout_after,
        };
        *stage = ConnectStage::Greeting;
        match conn.read_status().await? {
            200 | 201 => {}
            code => return Err(conn.unexpected(code)),
        }
        let greeted = Instant::now();
        *stage = ConnectStage::Auth;
        if let Some((user, secret)) = &endpoint.login {
            conn.authenticate(user, secret.reveal()).await?;
        }
        let ms = |from: Instant, to: Instant| to.duration_since(from).as_millis();
        tracing::debug!(
            host = endpoint.host.as_str(),
            peer = ?peer,
            dns_ms = ms(started, resolved),
            tcp_ms = ms(resolved, connected),
            tls_ms = ms(connected, secured),
            tls_resumed = resumed,
            greeting_ms = ms(secured, greeted),
            auth_ms = ms(greeted, Instant::now()),
            total_ms = ms(started, Instant::now()),
            "connection opened"
        );
        Ok(conn)
    }

    /// Requests not yet answered.
    #[cfg(test)]
    pub(crate) const fn pending(&self) -> usize {
        self.pending
    }

    /// Reads the reply to the oldest pending BODY request.
    #[cfg(test)]
    pub(crate) async fn read_body(&mut self) -> Result<Body, Error> {
        self.read_body_with(None, None, || {}).await
    }

    /// Queues a BODY command; nothing is sent until [`flush`](Self::flush).
    pub(crate) fn send_body(&mut self, message_id: &str) -> Result<(), Error> {
        self.queue(b"BODY <", message_id)
    }

    /// Queues a STAT command; nothing is sent until [`flush`](Self::flush).
    pub(crate) fn send_stat(&mut self, message_id: &str) -> Result<(), Error> {
        self.queue(b"STAT <", message_id)
    }

    fn queue(&mut self, command: &[u8], message_id: &str) -> Result<(), Error> {
        validate_message_id(message_id)?;
        self.write_buf.extend_from_slice(command);
        self.write_buf.extend_from_slice(message_id.as_bytes());
        self.write_buf.extend_from_slice(b">\r\n");
        self.pending += 1;
        Ok(())
    }

    /// Reads the reply to the oldest pending STAT request: `Ok` when the article exists.
    pub(crate) async fn read_stat(&mut self) -> Result<(), Error> {
        self.take_pending()?;
        match self.read_status().await? {
            223 => Ok(()),
            423 | 430 | 451 => Err(Error::NotFound),
            code => Err(self.unexpected(code)),
        }
    }

    fn take_pending(&mut self) -> Result<(), Error> {
        self.pending = self
            .pending
            .checked_sub(1)
            .ok_or(Error::InvalidArgument("no pending request"))?;
        Ok(())
    }

    /// Cheap round trip that keeps an idle connection alive and proves it still works.
    pub(crate) async fn keepalive(&mut self) -> Result<(), Error> {
        if self.pending > 0 {
            return Err(Error::InvalidArgument("requests pending"));
        }
        self.write_buf.extend_from_slice(b"DATE\r\n");
        self.flush().await?;
        match self.read_status().await? {
            111 => Ok(()),
            code => Err(self.unexpected(code)),
        }
    }

    /// Sends all queued commands in one write.
    pub(crate) async fn flush(&mut self) -> Result<(), Error> {
        if self.write_buf.is_empty() {
            return Ok(());
        }
        let stream = self.stream.get_mut();
        timeout(self.timeout, async {
            stream.write_all(&self.write_buf).await?;
            stream.flush().await
        })
        .await
        .map_err(|_| Error::Timeout)??;
        self.write_buf.clear();
        Ok(())
    }

    /// [`read_body`](Self::read_body), sending decoded bytes to `progress` as they arrive
    /// once it is wanted.
    /// With `begin`, an article for another part of the posted file (its `=ypart` offset
    /// is not `begin`) fails as [`Error::Yenc`] before any byte reaches `progress`.
    /// `replied` runs once the status line is in.
    pub(crate) async fn read_body_with(
        &mut self,
        progress: Option<&Progress>,
        begin: Option<u64>,
        replied: impl FnOnce(),
    ) -> Result<Body, Error> {
        self.take_pending()?;
        let code = self.read_status().await?;
        replied();
        match code {
            222 => {}
            // 451 is a provider-specific "article unavailable".
            423 | 430 | 451 => return Err(Error::NotFound),
            code => return Err(self.unexpected(code)),
        }

        let (file_size, part, total) = loop {
            self.read_line().await?;
            if is_terminator(&self.line) {
                return Err(Error::Yenc("missing =ybegin"));
            }
            if self.line.starts_with(b"=ybegin ") {
                break (
                    field::<u64>(&self.line, b"size"),
                    field::<u32>(&self.line, b"part"),
                    field::<u32>(&self.line, b"total"),
                );
            }
        };
        let Some(file_size) = file_size else {
            return self.fail_drained(Error::Yenc("missing =ybegin size")).await;
        };

        let other_part = |offset: u64| begin.is_some_and(|begin| begin != offset);
        let mut offset = 0;
        let mut expected = usize::try_from(file_size).unwrap_or(usize::MAX);
        // Whether the offset was checked against `begin`; a `=ypart` line split across
        // reads is only seen by the decoder, so the check waits for it or the first byte.
        let mut checked = false;
        if self.fill().await?.starts_with(b"=ypart ") {
            self.read_line().await?;
            match parse_ypart(&self.line) {
                Some((begin, len)) => (offset, expected) = (begin, len),
                None => return self.fail_drained(Error::Yenc("invalid =ypart")).await,
            }
            if other_part(offset) {
                return self.fail_drained(OTHER_PART).await;
            }
            checked = true;
        }

        let mut data = Vec::with_capacity(expected.min(MAX_DECODED_LEN) + DECODE_SLACK);
        let mut state = DecoderState::default();
        let mut crc = 0;
        // Decoded bytes already sent to `progress`.
        let mut sent = 0;
        // Another part found mid-data: decoded to its end and discarded, so the
        // connection stays in step without draining from inside an encoded line.
        let mut wrong = false;
        loop {
            if data.len() > MAX_DECODED_LEN {
                return Err(Error::TooLarge);
            }
            if data.capacity() == data.len() {
                data.reserve(READ_BUFFER_LEN);
            }
            let buf = self.fill().await?;
            let decoded = data.len();
            let (used, end) = decode_incremental(buf, &mut data, &mut state);
            crc = crc32(crc, &data[decoded..]);
            self.stream.consume(used);
            if !checked && data.len() > decoded {
                checked = true;
                wrong = other_part(offset);
            }
            if wrong {
                data.clear();
            } else if let Some(progress) = progress.filter(|progress| {
                data.len() > sent
                    && progress.wanted.load(Ordering::Relaxed)
                    && !progress.tx.is_closed()
            }) {
                let _ = progress.tx.send((sent, data[sent..].to_vec()));
                sent = data.len();
            }
            match end {
                DecodeEnd::None => {}
                DecodeEnd::Article => {
                    if wrong || (!checked && other_part(offset)) {
                        return Err(OTHER_PART);
                    }
                    // Without `=yend`, only the length shows the article is whole.
                    if data.len() < expected {
                        return Err(Error::Yenc("article ended before its announced size"));
                    }
                    break;
                }
                DecodeEnd::Control => {
                    // Rest of a `=y…` line; data resumes at a line start.
                    self.read_line().await?;
                    state = DecoderState::default();
                    if wrong {
                        if self.line.starts_with(b"end") {
                            self.drain().await?;
                            return Err(OTHER_PART);
                        }
                    } else if self.line.starts_with(b"part ") {
                        match parse_ypart(&self.line) {
                            Some((begin, _)) if other_part(begin) => {
                                return self.fail_drained(OTHER_PART).await;
                            }
                            Some((begin, len)) => {
                                (offset, expected) = (begin, len);
                                let fits = len.min(MAX_DECODED_LEN) + DECODE_SLACK;
                                if data.is_empty() && data.capacity() > fits {
                                    data = Vec::with_capacity(fits);
                                }
                            }
                            None if !checked => {
                                return self.fail_drained(Error::Yenc("invalid =ypart")).await;
                            }
                            None => {}
                        }
                        checked = true;
                    } else if self.line.starts_with(b"end") {
                        let key: &[u8] = if part.is_some() { b"pcrc32" } else { b"crc32" };
                        let posted = crc_field(&self.line, key);
                        self.drain().await?;
                        if !checked && other_part(offset) {
                            return Err(OTHER_PART);
                        }
                        if let Some(expected) = posted.filter(|&expected| expected != crc) {
                            return Err(Error::CrcMismatch {
                                expected,
                                actual: crc,
                            });
                        }
                        break;
                    }
                }
            }
        }
        Ok(Body {
            data: data.into(),
            offset,
            file_size,
            part,
            total,
        })
    }

    async fn authenticate(&mut self, username: &str, password: &str) -> Result<(), Error> {
        if username.is_empty()
            || !username.bytes().all(|b| b.is_ascii_graphic())
            || password.bytes().any(|b| b == b'\r' || b == b'\n')
        {
            return Err(Error::InvalidArgument("credentials"));
        }

        self.write_buf.extend_from_slice(b"AUTHINFO USER ");
        self.write_buf.extend_from_slice(username.as_bytes());
        self.write_buf.extend_from_slice(b"\r\n");
        self.flush().await?;
        match self.read_status().await? {
            281 => return Ok(()),
            381 => {}
            code => return Err(self.rejected(code)),
        }
        self.write_buf.extend_from_slice(b"AUTHINFO PASS ");
        self.write_buf.extend_from_slice(password.as_bytes());
        self.write_buf.extend_from_slice(b"\r\n");
        self.flush().await?;
        match self.read_status().await? {
            281 => Ok(()),
            code => Err(self.rejected(code)),
        }
    }

    /// Buffered bytes, reading more from the socket if none are buffered.
    async fn fill(&mut self) -> Result<&[u8], Error> {
        let buf = timeout(self.timeout, self.stream.fill_buf())
            .await
            .map_err(|_| Error::Timeout)??;
        if buf.is_empty() {
            return Err(Error::Closed);
        }
        Ok(buf)
    }

    /// Reads one full line, including its `\n`, into `self.line`.
    async fn read_line(&mut self) -> Result<(), Error> {
        self.line.clear();
        let mut limited = (&mut self.stream).take(MAX_LINE_LEN);
        let n = timeout(self.timeout, limited.read_until(b'\n', &mut self.line))
            .await
            .map_err(|_| Error::Timeout)??;
        if n == 0 {
            return Err(Error::Closed);
        }
        if self.line.last() != Some(&b'\n') {
            // Over-long line, or EOF mid-line.
            return Err(Error::Protocol);
        }
        Ok(())
    }

    async fn read_status(&mut self) -> Result<u16, Error> {
        self.read_line().await?;
        self.line
            .get(..3)
            .filter(|digits| digits.iter().all(u8::is_ascii_digit))
            .map(|digits| {
                digits
                    .iter()
                    .fold(0, |code, &d| code * 10 + u16::from(d - b'0'))
            })
            .ok_or(Error::Protocol)
    }

    /// [`Error::Status`] with the text of the status line just read.
    fn unexpected(&self, code: u16) -> Error {
        Error::Status {
            code,
            reply: self.reply(),
        }
    }

    fn rejected(&self, code: u16) -> Error {
        Error::AuthRejected {
            code,
            reply: self.reply(),
        }
    }

    /// Text of the status line just read, cleaned for logs.
    fn reply(&self) -> Box<str> {
        let text = String::from_utf8_lossy(self.line.get(3..).unwrap_or_default());
        let reply: String = text.chars().filter(|c| !c.is_control()).collect();
        let reply = reply.trim();
        let mut end = reply.len().min(MAX_REPLY_LEN);
        while !reply.is_char_boundary(end) {
            end -= 1;
        }
        reply[..end].into()
    }

    /// Skips lines through the article terminator.
    async fn drain(&mut self) -> Result<(), Error> {
        while !is_terminator(&self.line) {
            self.read_line().await?;
        }
        Ok(())
    }

    /// Drains the rest of the article so the connection stays usable, then fails.
    async fn fail_drained<T>(&mut self, error: Error) -> Result<T, Error> {
        self.line.clear();
        self.drain().await?;
        Err(error)
    }
}

pub(crate) fn validate_message_id(message_id: &str) -> Result<(), Error> {
    if message_id.is_empty()
        || message_id.len() > MAX_MESSAGE_ID_LEN
        || !message_id
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'<' && b != b'>')
    {
        return Err(Error::InvalidArgument("message-id"));
    }
    Ok(())
}

fn is_terminator(line: &[u8]) -> bool {
    matches!(line, b".\r\n" | b".\n")
}

/// `(offset, len)` from `=ypart begin=… end=…` (one-based, inclusive).
fn parse_ypart(line: &[u8]) -> Option<(u64, usize)> {
    let begin = field::<u64>(line, b"begin")?;
    let end = field::<u64>(line, b"end")?;
    let len = end.checked_sub(begin)?.checked_add(1)?;
    Some((begin.checked_sub(1)?, usize::try_from(len).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dropped(Arc<AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn connect_addresses_skips_a_stalled_address() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = listener.local_addr().unwrap();
        let stalled: std::net::SocketAddr = "192.0.2.1:119".parse().unwrap();
        let dropped = Arc::new(AtomicBool::new(false));
        let dropped_first = Arc::new(AtomicBool::new(false));
        let start = tokio::time::Instant::now();
        let deadline = start + Duration::from_secs(1);

        let tcp = connect_addresses(&[stalled, good], deadline, |addr| {
            let guard = (addr == stalled).then(|| Dropped(Arc::clone(&dropped)));
            if addr == good {
                dropped_first.store(dropped.load(Ordering::SeqCst), Ordering::SeqCst);
            }
            async move {
                if let Some(_guard) = guard {
                    std::future::pending::<()>().await;
                }
                TcpStream::connect(addr).await
            }
        })
        .await
        .unwrap();
        assert_eq!(tcp.peer_addr().unwrap(), good);
        assert!(
            dropped_first.load(Ordering::SeqCst),
            "the stalled attempt ended first"
        );
        // Half the budget went to the stalled address, not all of it.
        assert!(
            start.elapsed() < Duration::from_millis(900),
            "{:?}",
            start.elapsed()
        );

        // A single address keeps the whole budget.
        let tcp = connect_addresses(
            &[good],
            tokio::time::Instant::now() + Duration::from_secs(1),
            |addr| async move {
                tokio::time::sleep(Duration::from_millis(700)).await;
                TcpStream::connect(addr).await
            },
        )
        .await
        .unwrap();
        assert_eq!(tcp.peer_addr().unwrap(), good);
    }
}
