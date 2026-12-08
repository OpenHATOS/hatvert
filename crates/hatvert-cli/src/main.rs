//! `hatvert`: command-line interface.

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use hatvert_core::client::Client;
use hatvert_core::protocol::{CreateVmRequest, DEFAULT_ADDR, JobStatus, Request, Response};
use std::time::Duration;

#[derive(Parser)]
#[command(name = "hatvert", version, about = "Manage VMs across hosts and hypervisors")]
struct Cli {
    /// Address of the hatvertd service.
    #[arg(long, env = "HATVERT_ADDR", default_value = DEFAULT_ADDR, global = true)]
    addr: String,

    /// Print machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check that the service is reachable.
    Ping,
    /// Work with configured hosts.
    #[command(subcommand)]
    Host(HostCommand),
    /// Work with virtual machines.
    #[command(subcommand)]
    Vm(VmCommand),
    /// Work with installable operating system images.
    #[command(subcommand)]
    Image(ImageCommand),
}

#[derive(Subcommand)]
enum ImageCommand {
    /// List the operating systems hatvert can install.
    List,
}

#[derive(Subcommand)]
enum HostCommand {
    List,
}

#[derive(Subcommand)]
enum VmCommand {
    List,
    /// Create a VM from an installer image and boot it.
    Create {
        /// Image id, from `hatvert image list`.
        #[arg(long)]
        image: String,
        #[arg(long)]
        name: String,
        #[arg(long, default_value_t = 64)]
        disk_gib: u64,
        #[arg(long, default_value_t = 4)]
        cpus: u32,
        #[arg(long, default_value_t = 8192)]
        memory_mib: u64,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let client = Client::new(&cli.addr);

    let request = match cli.command {
        Command::Ping => Request::Ping,
        Command::Host(HostCommand::List) => Request::ListHosts,
        Command::Vm(VmCommand::List) => Request::ListVms,
        Command::Image(ImageCommand::List) => Request::ListImages,
        Command::Vm(VmCommand::Create { image, name, disk_gib, cpus, memory_mib }) => {
            return create_vm(
                &client,
                CreateVmRequest { image_id: image, name, disk_gib, cpus, memory_mib },
            )
            .await;
        }
    };
    let response = client.request(&request).await?;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&response)?);
        return Ok(());
    }
    match response {
        Response::Pong { version } => println!("hatvertd {version} is up"),
        Response::Hosts { hosts } => {
            for h in hosts {
                println!("{}\t{}", h.id, h.name);
            }
        }
        Response::Vms { vms } if vms.is_empty() => println!("no VMs"),
        Response::Vms { vms } => {
            for vm in vms {
                println!("{}\t{}\t{}\t{}", vm.host, vm.id, vm.spec.backend, vm.state);
            }
        }
        Response::Images { images } => {
            for i in images {
                println!("{}\t{} {}", i.id, i.name, i.version);
            }
        }
        Response::Job { .. } | Response::JobState { .. } => {
            bail!("unexpected response from the service")
        }
        Response::Error { message } => bail!(message),
    }
    Ok(())
}

/// Start a create job and follow it, printing a line whenever its status changes.
async fn create_vm(client: &Client, req: CreateVmRequest) -> Result<()> {
    let Response::Job { id } = client.request(&Request::CreateVm(req)).await? else {
        bail!("unexpected response from the service");
    };
    let mut last = String::new();
    loop {
        let Response::JobState { status } = client.request(&Request::GetJob { id: id.clone() }).await?
        else {
            bail!("unexpected response from the service");
        };
        let line = format_status(&status);
        if line != last {
            println!("{line}");
            last = line;
        }
        match status {
            JobStatus::Running { .. } => return Ok(()),
            JobStatus::Failed { message } => bail!(message),
            _ => tokio::time::sleep(Duration::from_secs(1)).await,
        }
    }
}

fn format_status(status: &JobStatus) -> String {
    match status {
        JobStatus::Downloading { done, total } if *total > 0 => {
            format!("downloading {}%", done * 100 / total)
        }
        JobStatus::Downloading { .. } => "downloading".to_owned(),
        JobStatus::Verifying => "verifying".to_owned(),
        JobStatus::Starting => "starting".to_owned(),
        JobStatus::Running { vm } => format!("running ({})", vm.id),
        JobStatus::Failed { message } => format!("failed: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hatvert_core::model::{Arch, BackendKind, HostId, Vm, VmId, VmSpec, VmState};

    fn vm() -> Vm {
        Vm {
            id: VmId("fedora-ab12cd".into()),
            host: HostId::local(),
            spec: VmSpec {
                name: "fedora".into(),
                backend: BackendKind::AppleVirtualization,
                arch: Arch::Aarch64,
                cpus: 4,
                memory_mib: 8192,
                disk: String::new(),
                cdrom: None,
            },
            state: VmState::Running,
        }
    }

    #[test]
    fn formats_each_status() {
        let half = JobStatus::Downloading { done: 1_493_550_080, total: 2_987_100_160 };
        assert_eq!(format_status(&half), "downloading 50%");
        assert_eq!(format_status(&JobStatus::Downloading { done: 0, total: 0 }), "downloading");
        assert_eq!(format_status(&JobStatus::Verifying), "verifying");
        assert_eq!(format_status(&JobStatus::Starting), "starting");
        assert_eq!(format_status(&JobStatus::Running { vm: vm() }), "running (fedora-ab12cd)");
        assert_eq!(
            format_status(&JobStatus::Failed { message: "no entitlement".into() }),
            "failed: no entitlement"
        );
    }

    #[test]
    fn only_running_and_failed_are_terminal() {
        assert!(JobStatus::Running { vm: vm() }.is_terminal());
        assert!(JobStatus::Failed { message: String::new() }.is_terminal());
        assert!(!JobStatus::Downloading { done: 1, total: 2 }.is_terminal());
        assert!(!JobStatus::Verifying.is_terminal());
        assert!(!JobStatus::Starting.is_terminal());
    }

    #[test]
    fn create_command_parses_with_defaults() {
        let cli = Cli::try_parse_from(["hatvert", "vm", "create", "--image", "fedora-workstation", "--name", "f"])
            .unwrap();
        let Command::Vm(VmCommand::Create { image, name, disk_gib, cpus, memory_mib }) = cli.command else {
            panic!("not a create command")
        };
        assert_eq!((image.as_str(), name.as_str()), ("fedora-workstation", "f"));
        assert_eq!((disk_gib, cpus, memory_mib), (64, 4, 8192));
    }
}
