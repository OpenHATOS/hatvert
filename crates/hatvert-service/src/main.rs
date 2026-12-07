//! `hatvertd`: owns host and VM state and serves the CLI and GUI.

use anyhow::Result;
use hatvert_core::model::{Host, Vm};
use hatvert_core::protocol::{DEFAULT_ADDR, Request, Response};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

/// In-memory state for now. Persistence and per-host backend polling land here.
struct State {
    hosts: Vec<Host>,
    vms: Vec<Vm>,
}

fn handle(state: &State, req: Request) -> Response {
    match req {
        Request::Ping => Response::Pong {
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        Request::ListHosts => Response::Hosts {
            hosts: state.hosts.clone(),
        },
        Request::ListVms => Response::Vms {
            vms: state.vms.clone(),
        },
    }
}

async fn serve(stream: TcpStream, state: &State) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    while let Some(line) = lines.next_line().await? {
        let resp = match serde_json::from_str::<Request>(&line) {
            Ok(req) => handle(state, req),
            Err(e) => Response::Error {
                message: format!("bad request: {e}"),
            },
        };
        let mut out = serde_json::to_vec(&resp)?;
        out.push(b'\n');
        write.write_all(&out).await?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let addr = std::env::var("HATVERT_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    let listener = TcpListener::bind(&addr).await?;
    info!("hatvertd listening on {addr}");

    let state: &'static State = Box::leak(Box::new(State {
        hosts: vec![Host::local()],
        vms: Vec::new(),
    }));

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = accepted?;
                tokio::spawn(async move {
                    if let Err(e) = serve(stream, state).await {
                        warn!("connection from {peer} ended: {e}");
                    }
                });
            }
            _ = tokio::signal::ctrl_c() => {
                info!("shutting down");
                return Ok(());
            }
        }
    }
}
