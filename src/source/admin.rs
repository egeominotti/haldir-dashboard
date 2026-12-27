//! Asks Haldir's admin API over one connection that stays open between questions.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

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

pub struct Admin {
    endpoint: Endpoint,
    open: Option<SendRequest<Empty<Bytes>>>,
}

impl Admin {
    pub const fn new(endpoint: Endpoint) -> Self {
        Self { endpoint, open: None }
    }

    pub async fn get(&mut self, path: &str) -> Result<String, AdminError> {
        let limit = if path == BANS { BANS_LIMIT } else { LIMIT };
        let result = tokio::time::timeout(limit, async {
            // A connection kept from last time may have been closed by the other side.
            let kept = self.open.is_some();
            match self.ask(path).await {
                Err(AdminError::Closed) if kept => self.ask(path).await,
                other => other,
            }
        });
        let result = result.await.unwrap_or(Err(AdminError::Silent));
        if result.is_err() {
            self.open = None;
        }
        result
    }

    pub(super) async fn reloads(&mut self) -> Reloads {
        match self.get("/metrics").await {
            // Counted from the first one on.
            Ok(text) => Reloads::Count(crate::parse::metrics(&text).reloads.unwrap_or(0)),
            Err(AdminError::Refused(_)) => Reloads::Hidden,
            Err(AdminError::Closed | AdminError::Silent) => Reloads::Unknown,
        }
    }

    async fn ask(&mut self, path: &str) -> Result<String, AdminError> {
        let mut sender = match self.open.take() {
            Some(sender) => sender,
            None => self.connect().await?,
        };
        let request = Request::get(path).header("host", "localhost").body(Empty::new());
        let request = request.map_err(|_| AdminError::Closed)?;
        let response = sender.send_request(request).await.map_err(|_| AdminError::Closed)?;
        let status = response.status();
        let body = Limited::new(response.into_body(), MAX_BODY).collect().await;
        let mut body = body.map_err(|_| AdminError::Closed)?.aggregate();
        self.open = Some(sender);
        if !status.is_success() {
            return Err(AdminError::Refused(status));
        }
        let bytes = body.copy_to_bytes(body.remaining());
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn connect(&self) -> Result<SendRequest<Empty<Bytes>>, AdminError> {
        match &self.endpoint {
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
}
