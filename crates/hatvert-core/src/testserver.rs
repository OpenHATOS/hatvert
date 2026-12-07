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
    /// close the connection.
    Truncated { body: Vec<u8>, send: usize },
}

#[derive(Default)]
struct State {
    routes: Mutex<HashMap<String, Route>>,
    hits: Mutex<HashMap<(String, String), usize>>,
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
                    *state
                        .hits
                        .lock()
                        .unwrap()
                        .entry((method.clone(), path.clone()))
                        .or_default() += 1;

                    let route = state.routes.lock().unwrap().get(&path).cloned();
                    let Some(route) = route else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    };
                    let (body, send) = match route {
                        Route::Body(body) => {
                            let n = body.len();
                            (body, n)
                        }
                        Route::Truncated { body, send } => (body, send),
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    if method != "HEAD" {
                        let _ = stream.write_all(&body[..send]).await;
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
