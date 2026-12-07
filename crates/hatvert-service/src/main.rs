//! `hatvertd`: owns host and VM state and serves the CLI and GUI.

use anyhow::Result;

mod jobs;
use hatvert_core::backend::Hypervisor;
use hatvert_core::catalog;
use hatvert_core::backend::apple::AppleVirtualizationBackend;
use hatvert_core::model::{Host, HostKind, Vm};
use hatvert_core::protocol::{DEFAULT_ADDR, Request, Response};
use hatvert_core::transport::transport_for;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

/// Configured hosts. Persistence lands here.
struct State {
    hosts: Vec<Host>,
    jobs: jobs::Jobs,
}

/// Ask every host's backends what is running. Failures are logged and skipped
/// so one unreachable host or backend doesn't hide the rest.
async fn collect_vms(state: &State) -> Vec<Vm> {
    let mut vms = Vec::new();
    for host in &state.hosts {
        // Only the local Mac is probed for now. Remote hosts need their OS
        // detected first; QEMU listing needs a state directory.
        if matches!(host.kind, HostKind::Local) && cfg!(target_os = "macos") {
            let apple =
                AppleVirtualizationBackend::new(transport_for(&host.kind), host.id.clone());
            match apple.list().await {
                Ok(found) => vms.extend(found),
                Err(e) => warn!("apple-virtualization on {}: {e}", host.id),
            }
        }
    }
    vms
}

async fn handle(state: &State, req: Request) -> Response {
    match req {
        Request::Ping => Response::Pong {
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        Request::ListHosts => Response::Hosts {
            hosts: state.hosts.clone(),
        },
        Request::ListVms => Response::Vms {
            vms: collect_vms(state).await,
        },
        Request::ListImages => Response::Images {
            images: catalog::all().iter().map(Into::into).collect(),
        },
        Request::CreateVm(req) => match state.jobs.start(req, jobs::JobEnv::from_system()).await {
            Ok(id) => Response::Job { id },
            Err(e) => Response::Error { message: e.to_string() },
        },
        Request::GetJob { id } => match state.jobs.get(&id) {
            Some(status) => Response::JobState { status },
            None => Response::Error { message: "unknown job".to_owned() },
        },
    }
}

async fn serve(stream: TcpStream, state: &State) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    while let Some(line) = lines.next_line().await? {
        let resp = match serde_json::from_str::<Request>(&line) {
            Ok(req) => handle(state, req).await,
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
        jobs: jobs::Jobs::default(),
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
