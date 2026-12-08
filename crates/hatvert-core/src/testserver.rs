//! A tiny in-process HTTP/1.1 server for tests: serves fixed bodies, can cut a
//! response short, and counts requests per method and path.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

#[derive(Clone)]
pub enum Route {
    /// Serve the whole body.
    Body(Vec<u8>),
    /// Promise the whole body in `Content-Length`, send only `send` bytes, then
    /// close the connection. Every response is cut short.
    Truncated { body: Vec<u8>, send: usize },
    /// Like `Truncated`, but only the first GET is cut short; later ones are
    /// served in full (and honour `Range`).
    TruncateFirst { body: Vec<u8>, send: usize },
}

#[derive(Default)]
struct State {
    routes: Mutex<HashMap<String, Route>>,
    hits: Mutex<HashMap<(String, String), usize>>,
    bytes_sent: Mutex<HashMap<String, usize>>,
    ignore_ranges: std::sync::atomic::AtomicBool,
}

pub struct TestServer {
    /// `http://127.0.0.1:<port>`
    pub base: String,
    state: Arc<State>,
    task: JoinHandle<()>,
}

impl TestServer {
    pub async fn start(routes: Vec<(&str, Route)>) -> Self {
        let state = Arc::new(State::default());
        for (path, route) in routes {
            state.routes.lock().unwrap().insert(path.to_owned(), route);
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let shared = state.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let state = shared.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let mut parts = head.lines().next().unwrap_or_default().split(' ');
                    let (method, path) = (
                        parts.next().unwrap_or_default().to_owned(),
                        parts.next().unwrap_or_default().to_owned(),
                    );
                    let hit = {
                        let mut hits = state.hits.lock().unwrap();
                        let count = hits.entry((method.clone(), path.clone())).or_default();
                        *count += 1;
                        *count
                    };
                    let range_start = head.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if !name.eq_ignore_ascii_case("range") {
                            return None;
                        }
                        value.trim().strip_prefix("bytes=")?.strip_suffix('-')?.parse::<usize>().ok()
                    });
                    let range_start = range_start
                        .filter(|_| !state.ignore_ranges.load(std::sync::atomic::Ordering::Relaxed));

                    let route = state.routes.lock().unwrap().get(&path).cloned();
                    let Some(route) = route else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    };
                    let (body, cut) = match route {
                        Route::Body(body) => (body, None),
                        Route::Truncated { body, send } => (body, Some(send)),
                        Route::TruncateFirst { body, send } => {
                            (body, (method == "GET" && hit == 1).then_some(send))
                        }
                    };
                    let start = range_start.unwrap_or(0).min(body.len());
                    let remaining = &body[start..];
                    let header = if range_start.is_some() {
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                            remaining.len(),
                            start,
                            body.len().saturating_sub(1),
                            body.len()
                        )
                    } else {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                    };
                    let _ = stream.write_all(header.as_bytes()).await;
                    if method != "HEAD" {
                        let payload = if range_start.is_some() { remaining } else { &body[..] };
                        let send = cut.map_or(payload.len(), |n| n.min(payload.len()));
                        let _ = stream.write_all(&payload[..send]).await;
                        *state.bytes_sent.lock().unwrap().entry(path).or_default() += send;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { base, state, task }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// Replace (or add) what a path serves.
    pub fn set_route(&self, path: &str, route: Route) {
        self.state.routes.lock().unwrap().insert(path.to_owned(), route);
    }

    /// Make the server answer `Range` requests with the whole body (status 200).
    pub fn ignore_ranges(&self) {
        self.state.ignore_ranges.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Total body bytes written for `path` across all requests.
    pub fn bytes_sent(&self, path: &str) -> usize {
        self.state.bytes_sent.lock().unwrap().get(path).copied().unwrap_or(0)
    }

    /// How many requests of `method` arrived for `path`.
    pub fn hits(&self, method: &str, path: &str) -> usize {
        self.state
            .hits
            .lock()
            .unwrap()
            .get(&(method.to_owned(), path.to_owned()))
            .copied()
            .unwrap_or(0)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}
