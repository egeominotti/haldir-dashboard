//! Who may talk to the dashboard: this computer, through a link printed in its terminal.

use std::net::SocketAddr;
use std::sync::{Mutex, PoisonError};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{COOKIE, HOST, ORIGIN};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::api::{ApiError, App};
use crate::browser::is_stranger;

pub struct Session {
    port: u16,
    code: Mutex<String>,
    cookie: String,
    /// Asked together with the cookie, because browsers send cookies to every port of this
    /// computer, where someone else may be listening.
    token: String,
}

/// What a browser gets for a code.
pub struct Pass {
    pub cookie: String,
    pub token: String,
}

impl Session {
    pub fn new(port: u16) -> Result<Self, getrandom::Error> {
        Ok(Self { port, code: Mutex::new(random_hex()?), cookie: random_hex()?, token: random_hex()? })
    }

    /// Address to open. The code sits after `#`, so it is never sent in a request line or logged.
    pub fn link(&self) -> String {
        let code = self.code.lock().unwrap_or_else(PoisonError::into_inner);
        format!("http://127.0.0.1:{}/#code={code}", self.port)
    }

    /// Exchanges a code for a pass. Each code works once.
    pub fn redeem(&self, given: &str) -> Option<Pass> {
        let mut code = self.code.lock().unwrap_or_else(PoisonError::into_inner);
        if !same(given, &code) {
            return None;
        }
        *code = random_hex().ok()?;
        let cookie = format!("{}={}; Path=/; HttpOnly; SameSite=Strict", self.name(), self.cookie);
        Some(Pass { cookie, token: self.token.clone() })
    }

    /// Browsers share cookies between ports of one host, so the port is part of the name.
    fn name(&self) -> String {
        format!("haldir_dashboard_{}", self.port)
    }

    fn knows(&self, request: &Request) -> bool {
        let headers = request.headers();
        let given = headers.get("x-haldir-token").and_then(|v| v.to_str().ok());
        // A live stream cannot carry headers of its own.
        let stream = request.uri().path() == "/api/stream";
        let given = given.or_else(|| request.uri().query()?.strip_prefix("token=").filter(|_| stream));
        given.is_some_and(|token| same(token, &self.token)) && self.has_cookie(headers)
    }

    fn has_cookie(&self, headers: &HeaderMap) -> bool {
        let name = self.name();
        headers
            .get_all(COOKIE)
            .iter()
            // Cookies of other programs on this computer come along, with any text in them.
            .flat_map(|v| v.as_bytes().split(|b| *b == b';'))
            .filter_map(|pair| std::str::from_utf8(pair).ok()?.trim().split_once('='))
            .any(|(key, value)| key == name && same(value, &self.cookie))
    }

    /// Blocks other sites (`Origin`) and DNS names pointed at this computer (`Host`).
    fn is_local(&self, method: &Method, headers: &HeaderMap) -> bool {
        let mut hosts = vec![format!("127.0.0.1:{}", self.port), format!("localhost:{}", self.port)];
        // Browsers leave out the usual port.
        if self.port == 80 {
            hosts.extend(["127.0.0.1".into(), "localhost".into()]);
        }
        let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
        let host_ok = text(HOST).is_some_and(|h| hosts.iter().any(|ok| ok == h));
        let origin_ok = match text(ORIGIN) {
            Some(origin) => origin.strip_prefix("http://").is_some_and(|o| hosts.iter().any(|ok| ok == o)),
            None => !headers.contains_key(ORIGIN) && method == Method::GET,
        };
        host_ok && origin_ok
    }
}

pub async fn guard(State(app): State<App>, request: Request, next: Next) -> Response {
    if !app.session.is_local(request.method(), request.headers()) {
        return ApiError(StatusCode::FORBIDDEN, "This address is not allowed.".into()).into_response();
    }
    let path = request.uri().path();
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
    if path == "/api/session" && peer.is_some_and(|peer| is_stranger(peer.0)) {
        return ApiError(StatusCode::FORBIDDEN, "This link belongs to another user.".into()).into_response();
    }
    if path.starts_with("/api/") && path != "/api/session" && !app.session.knows(&request) {
        let text = "Open the link printed in the terminal where haldir-dashboard is running.";
        return ApiError(StatusCode::UNAUTHORIZED, text.into()).into_response();
    }
    next.run(request).await
}

pub(crate) fn random_hex() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 24];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Compares without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}
