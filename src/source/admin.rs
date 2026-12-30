//! Asks Haldir's admin API over one connection that stays open between questions.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::{Buf, Bytes};
use hyper::client::conn::http1::{SendRequest, handshake};
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::{TcpStream, UnixStream};

use super::taken::Reloads;

const LIMIT: Duration = Duration::from_secs(8);
pub const BANS: &str = "/_haldir/admin/bans";
/// Many bans take several megabytes, and a connection can be slow.
const BANS_LIMIT: Duration = Duration::from_secs(40);
/// How long one question may stay without an answer before it is asked anew.
const PATIENCE: Duration = Duration::from_secs(120);
/// Tens of thousands of bans fit.
const MAX_BODY: usize = 16 << 20;

#[derive(Debug, Clone)]
pub enum Endpoint {
    Unix(PathBuf),
    Tcp(SocketAddr),
}

#[derive(Debug, PartialEq, Eq)]
pub enum AdminError {
    /// Nobody listens: Haldir is not running.
    Closed,
    /// No answer in time: the connection may be gone.
    Silent,
    /// It answered, but not with what was asked.
    Refused(StatusCode),
}

type Sender = SendRequest<Empty<Bytes>>;
/// With the connection it came through, for the next question.
type Answer = Result<(String, Sender), AdminError>;

pub struct Admin {
    endpoint: Endpoint,
    open: Option<Sender>,
    waiting: Option<Asked>,
}

/// A question that was not answered yet.
struct Asked {
    path: String,
    since: Instant,
    answer: Pin<Box<dyn Future<Output = Answer> + Send>>,
}

impl Admin {
    pub const fn new(endpoint: Endpoint) -> Self {
        Self { endpoint, open: None, waiting: None }
    }

    pub async fn get(&mut self, path: &str) -> Result<String, AdminError> {
        self.get_within(path, if path == BANS { BANS_LIMIT } else { LIMIT }).await
    }

    async fn get_within(&mut self, path: &str, limit: Duration) -> Result<String, AdminError> {
        // Through ssh a connection to a Haldir that hangs stays open, here and there, until that Haldir
        // closes it. So the same one is waited for, not one more each time.
        let kept = self.waiting.take().filter(|q| q.path == path && q.since.elapsed() < PATIENCE);
        // One kept from last time may have been closed by the other side.
        let mut old = kept.is_some() || self.open.is_some();
        let mut asked = kept.unwrap_or_else(|| self.ask(path));
        let answer = tokio::time::timeout(limit, async {
            loop {
                match (&mut asked.answer).await {
                    Err(AdminError::Closed) if old => (old, asked) = (false, self.ask(path)),
                    other => break other,
                }
            }
        });
        match answer.await {
            Ok(Ok((text, sender))) => {
                self.open = Some(sender);
                Ok(text)
            }
            Ok(Err(err)) => Err(err),
            Err(_) => {
                self.waiting = Some(asked);
                Err(AdminError::Silent)
            }
        }
    }

    fn ask(&mut self, path: &str) -> Asked {
        let answer = Box::pin(ask(self.endpoint.clone(), self.open.take(), path.to_owned()));
        Asked { path: path.to_owned(), since: Instant::now(), answer }
    }

    pub(super) async fn reloads(&mut self) -> Reloads {
        // What comes to an older question is the count of then, and Haldir may have read its file since.
        if self.waiting.is_some() && matches!(self.get("/metrics").await, Err(AdminError::Silent)) {
            return Reloads::Unknown;
        }
        match self.get("/metrics").await {
            // Counted from the first one on.
            Ok(text) => Reloads::Count(crate::parse::metrics(&text).reloads.unwrap_or(0)),
            Err(AdminError::Refused(_)) => Reloads::Hidden,
            Err(AdminError::Closed | AdminError::Silent) => Reloads::Unknown,
        }
    }
}

async fn ask(endpoint: Endpoint, open: Option<Sender>, path: String) -> Result<(String, Sender), AdminError> {
    let mut sender = match open {
        Some(sender) => sender,
        None => connect(&endpoint).await?,
    };
    let request = Request::get(path).header("host", "localhost").body(Empty::new());
    let request = request.map_err(|_| AdminError::Closed)?;
    let response = sender.send_request(request).await.map_err(|_| AdminError::Closed)?;
    let status = response.status();
    let body = Limited::new(response.into_body(), MAX_BODY).collect().await;
    let mut body = body.map_err(|_| AdminError::Closed)?.aggregate();
    if !status.is_success() {
        return Err(AdminError::Refused(status));
    }
    let bytes = body.copy_to_bytes(body.remaining());
    Ok((String::from_utf8_lossy(&bytes).into_owned(), sender))
}

async fn connect(endpoint: &Endpoint) -> Result<Sender, AdminError> {
    match endpoint {
        Endpoint::Unix(path) => {
            let stream = UnixStream::connect(path).await.map_err(|_| AdminError::Closed)?;
            let (sender, connection) =
                handshake(TokioIo::new(stream)).await.map_err(|_| AdminError::Closed)?;
            tokio::spawn(connection);
            Ok(sender)
        }
        Endpoint::Tcp(address) => {
            let stream = TcpStream::connect(address).await.map_err(|_| AdminError::Closed)?;
            let (sender, connection) =
                handshake(TokioIo::new(stream)).await.map_err(|_| AdminError::Closed)?;
            tokio::spawn(connection);
            Ok(sender)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_haldir_that_hangs_is_not_given_one_connection_after_another() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut admin = Admin::new(Endpoint::Tcp(listener.local_addr().unwrap()));
        let mut open = Vec::new();
        for _ in 0..5 {
            let asked = admin.get_within("/metrics", Duration::from_millis(100)).await;
            assert_eq!(asked, Err(AdminError::Silent));
            while let Ok(Ok((stream, _))) =
                tokio::time::timeout(Duration::from_millis(20), listener.accept()).await
            {
                open.push(stream);
            }
        }
        assert_eq!(open.len(), 1);
        // It goes on, and answers what it was asked.
        let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
        tokio::io::AsyncWriteExt::write_all(&mut open[0], answer).await.unwrap();
        assert_eq!(admin.get_within("/metrics", Duration::from_secs(5)).await, Ok("ok".into()));
        // It ends, and another one starts in its place.
        assert_eq!(admin.get_within("/metrics", Duration::from_millis(100)).await, Err(AdminError::Silent));
        open.clear();
        let next = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            tokio::io::AsyncWriteExt::write_all(&mut stream, answer).await.unwrap();
            stream
        };
        let (asked, _stream) = tokio::join!(admin.get_within("/metrics", Duration::from_secs(5)), next);
        assert_eq!(asked, Ok("ok".into()));
    }

    /// An answer that comes late tells the count of when it was asked, and Haldir may have read its file since.
    #[tokio::test]
    async fn the_count_of_reloads_is_never_from_before() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut admin = Admin::new(Endpoint::Tcp(listener.local_addr().unwrap()));
        assert_eq!(admin.get_within("/metrics", Duration::from_millis(100)).await, Err(AdminError::Silent));
        let (mut stream, _) = listener.accept().await.unwrap();
        let haldir = tokio::spawn(async move {
            for count in [4, 5] {
                let mut asked = [0; 512];
                assert!(tokio::io::AsyncReadExt::read(&mut stream, &mut asked).await.unwrap() > 0);
                let text = format!("haldir_config_reloads_total {count}\n");
                let answer = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{text}", text.len());
                tokio::io::AsyncWriteExt::write_all(&mut stream, answer.as_bytes()).await.unwrap();
            }
            stream
        });
        assert_eq!(admin.reloads().await, Reloads::Count(5));
        drop(haldir);
    }
}
