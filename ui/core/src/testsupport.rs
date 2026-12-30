//! A tiny in-process HTTP/1.1 server for unit tests: one request per connection, a
//! handler closure decides the answer from method, path and body.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

pub struct Request {
    pub method: String,
    pub path: String,
    pub body: String,
}

/// `(status, content-type, body)`
pub type Answer = (u16, &'static str, String);
pub type Handler = Box<dyn Fn(&Request) -> Answer + Send + Sync>;

pub struct MockServer {
    listener: TcpListener,
    pub handler: Arc<Handler>,
    down: Arc<std::sync::atomic::AtomicBool>,
}

impl MockServer {
    pub fn start(handler: impl Fn(&Request) -> Answer + Send + Sync + 'static) -> Arc<MockServer> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Arc::new(MockServer { listener, handler: Arc::new(Box::new(handler)), down: Arc::new(std::sync::atomic::AtomicBool::new(false)) });
        let s = server.clone();
        std::thread::spawn(move || {
            for stream in s.listener.incoming() {
                let Ok(stream) = stream else { break };
                let s = s.clone();
                std::thread::spawn(move || s.serve(stream));
            }
        });
        server
    }

    pub fn addr(&self) -> String {
        self.listener.local_addr().unwrap().to_string()
    }

    pub fn set_down(&self, down: bool) {
        self.down.store(down, std::sync::atomic::Ordering::SeqCst);
    }

    fn serve(&self, mut stream: TcpStream) {
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        // Read the head, then exactly content-length bytes.
        let (head_end, len) = loop {
            let n = match stream.read(&mut tmp) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            buf.extend_from_slice(&tmp[..n]);
            if let Some(p) = find(&buf, b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..p]).to_owned();
                let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                break (p + 4, len);
            }
            if buf.len() > 1 << 20 {
                return;
            }
        };
        while buf.len() < head_end + len {
            let n = match stream.read(&mut tmp) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            buf.extend_from_slice(&tmp[..n]);
        }
        let head = String::from_utf8_lossy(&buf[..head_end]).to_owned();
        let mut lines = head.lines();
        let first = lines.next().unwrap_or_default();
        let mut parts = first.split_whitespace();
        let method = parts.next().unwrap_or("").to_owned();
        let path = parts.next().unwrap_or("").to_owned();
        let body = String::from_utf8_lossy(&buf[head_end..head_end + len]).to_owned();
        let (status, ctype, body) = (self.handler)(&Request { method, path, body: body.to_string() });
        let reason = match status {
            200 => "OK",
            201 => "Created",
            400 => "Bad Request",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            413 => "Payload Too Large",
            415 => "Unsupported Media Type",
            500 => "Internal Server Error",
            _ => "Status",
        };
        let head = format!("HTTP/1.1 {status} {reason}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body.as_bytes());
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}
