//! `hatvert`: command-line interface.

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use hatvert_core::client::Client;
use hatvert_core::protocol::{DEFAULT_ADDR, Request, Response};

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
}

#[derive(Subcommand)]
enum HostCommand {
    List,
}

#[derive(Subcommand)]
enum VmCommand {
    List,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let client = Client::new(&cli.addr);

    let request = match cli.command {
        Command::Ping => Request::Ping,
        Command::Host(HostCommand::List) => Request::ListHosts,
        Command::Vm(VmCommand::List) => Request::ListVms,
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
        // Only produced by requests the CLI doesn't send yet (Task 9).
        Response::Images { .. } | Response::Job { .. } | Response::JobState { .. } => {
            bail!("unexpected response from the service")
        }
        Response::Error { message } => bail!(message),
    }
    Ok(())
}
