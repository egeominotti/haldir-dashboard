//! A small HTTP server that remembers what it was sent.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

pub struct Received {
    pub head: String,
    pub body: Value,
}

#[derive(Default)]
struct Shared {
    got: Mutex<Vec<Received>>,
    answer: Mutex<(u16, String, Duration)>,
    stop: AtomicBool,
}

pub struct Receiver {
    pub port: u16,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Receiver {
    pub fn start() -> Self {
        Self::on(0)
    }

    pub fn on(port: u16) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared::default());
        *shared.answer.lock().unwrap() = (200, "ok".into(), Duration::ZERO);
        let inner = Arc::clone(&shared);
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if inner.stop.load(Ordering::Relaxed) {
                    return;
                }
                serve(stream.unwrap(), &inner);
            }
        });
        Self { port, shared, thread: Some(thread) }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    pub fn answer(&self, code: u16, body: &str, after: Duration) {
        *self.shared.answer.lock().unwrap() = (code, body.into(), after);
    }

    pub fn take(&self) -> Vec<Received> {
        std::mem::take(&mut self.shared.got.lock().unwrap())
    }

    pub fn count(&self) -> usize {
        self.shared.got.lock().unwrap().len()
    }
}

fn serve(stream: TcpStream, shared: &Shared) {
    let mut reader = BufReader::new(stream);
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        head.push_str(&line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body = serde_json::from_slice(&body).unwrap();
    shared.got.lock().unwrap().push(Received { head, body });
    let (code, text, after) = shared.answer.lock().unwrap().clone();
    std::thread::sleep(after);
    let _ = write!(
        reader.get_mut(),
        "HTTP/1.1 {code} X\r\nLocation: /elsewhere\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // One connection wakes it up. On a busy computer that can fail, and it would be waited for for ever.
        for _ in 0..250 {
            if self.thread.as_ref().is_none_or(std::thread::JoinHandle::is_finished) {
                return;
            }
            let _ = TcpStream::connect(("127.0.0.1", self.port));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
