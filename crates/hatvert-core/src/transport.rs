//! Command execution on a host, local or remote.

use std::process::Output;

use async_trait::async_trait;
use tokio::process::Command;

use crate::error::{Error, Result};
use crate::model::HostKind;

/// A program and its arguments. No shell is involved on the local side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

impl CommandSpec {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Human-readable form for logs and error messages.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Runs commands on one host.
#[async_trait]
pub trait Transport: Send + Sync {
    /// Run `cmd` to completion and return its output. A non-zero exit status
    /// is an [`Error::CommandFailed`].
    async fn run(&self, cmd: &CommandSpec) -> Result<Output>;
}

#[async_trait]
impl Transport for Box<dyn Transport> {
    async fn run(&self, cmd: &CommandSpec) -> Result<Output> {
        (**self).run(cmd).await
    }
}

/// Runs commands on this machine.
#[derive(Debug, Default, Clone)]
pub struct LocalTransport;

#[async_trait]
impl Transport for LocalTransport {
    async fn run(&self, cmd: &CommandSpec) -> Result<Output> {
        let output = Command::new(&cmd.program).args(&cmd.args).output().await?;
        check(cmd, output)
    }
}

/// Runs commands on a remote machine through the system `ssh` client.
///
/// Shelling out keeps `~/.ssh/config`, agents, jump hosts and known-hosts
/// handling working exactly as the user already has them.
#[derive(Debug, Clone)]
pub struct SshTransport {
    pub address: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
}

impl SshTransport {
    /// Arguments passed to `ssh` to run `cmd` remotely.
    pub fn ssh_args(&self, cmd: &CommandSpec) -> Vec<String> {
        let mut args = vec!["-o".to_owned(), "BatchMode=yes".to_owned()];
        if let Some(port) = self.port {
            args.extend(["-p".to_owned(), port.to_string()]);
        }
        if let Some(identity) = &self.identity_file {
            args.extend(["-i".to_owned(), identity.clone()]);
        }
        args.push(match &self.user {
            Some(user) => format!("{user}@{}", self.address),
            None => self.address.clone(),
        });
        args.push("--".to_owned());
        // ssh joins the remaining arguments and hands them to the remote
        // shell, so every word must be quoted.
        args.push(shell_quote(&cmd.program));
        args.extend(cmd.args.iter().map(|a| shell_quote(a)));
        args
    }
}

#[async_trait]
impl Transport for SshTransport {
    async fn run(&self, cmd: &CommandSpec) -> Result<Output> {
        let output = Command::new("ssh").args(self.ssh_args(cmd)).output().await?;
        check(cmd, output)
    }
}

/// Build the right transport for a host.
pub fn transport_for(kind: &HostKind) -> Box<dyn Transport> {
    match kind {
        HostKind::Local => Box::new(LocalTransport),
        HostKind::Ssh {
            address,
            user,
            port,
            identity_file,
        } => Box::new(SshTransport {
            address: address.clone(),
            user: user.clone(),
            port: *port,
            identity_file: identity_file.clone(),
        }),
    }
}

fn check(cmd: &CommandSpec, output: Output) -> Result<Output> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(Error::CommandFailed {
            command: cmd.display(),
            status: output.status.to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

/// POSIX single-quote a word for a remote shell.
fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@,+".contains(c))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_unsafe_words() {
        assert_eq!(shell_quote("plain-1.img"), "plain-1.img");
        assert_eq!(shell_quote("has space"), "'has space'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn builds_ssh_args() {
        let t = SshTransport {
            address: "box.example".into(),
            user: Some("kerry".into()),
            port: Some(2222),
            identity_file: None,
        };
        let args = t.ssh_args(&CommandSpec::new("qemu-img").arg("info").arg("my disk.qcow2"));
        assert_eq!(
            args,
            [
                "-o", "BatchMode=yes", "-p", "2222", "kerry@box.example", "--", "qemu-img",
                "info", "'my disk.qcow2'"
            ]
        );
    }
}
