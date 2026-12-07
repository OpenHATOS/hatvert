//! Wire protocol between the service and its clients: one JSON value per
//! line over a local TCP connection.

use serde::{Deserialize, Serialize};

use crate::model::{Host, Vm};

/// Where `hatvertd` listens by default. Loopback only.
pub const DEFAULT_ADDR: &str = "127.0.0.1:7878";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Ping,
    ListHosts,
    ListVms,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Pong { version: String },
    Hosts { hosts: Vec<Host> },
    Vms { vms: Vec<Vm> },
    Error { message: String },
}
