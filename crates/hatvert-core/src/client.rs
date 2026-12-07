//! Client for talking to `hatvertd`.

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::error::{Error, Result};
use crate::protocol::{DEFAULT_ADDR, Request, Response};

#[derive(Debug, Clone)]
pub struct Client {
    addr: String,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(DEFAULT_ADDR)
    }
}

impl Client {
    pub fn new(addr: impl Into<String>) -> Self {
        Self { addr: addr.into() }
    }

    /// Send one request and wait for its response.
    pub async fn request(&self, req: &Request) -> Result<Response> {
        let stream = TcpStream::connect(&self.addr).await?;
        let (read, mut write) = stream.into_split();

        let mut line = serde_json::to_vec(req)?;
        line.push(b'\n');
        write.write_all(&line).await?;

        let mut reply = String::new();
        BufReader::new(read).read_line(&mut reply).await?;
        match serde_json::from_str(&reply)? {
            Response::Error { message } => Err(Error::Service(message)),
            other => Ok(other),
        }
    }
}
