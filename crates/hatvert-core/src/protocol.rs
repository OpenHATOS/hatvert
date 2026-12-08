//! Wire protocol between the service and its clients: one JSON value per
//! line over a local TCP connection.

use serde::{Deserialize, Serialize};

use crate::catalog::ImageInfo;
use crate::model::{Host, Vm};

/// Where `hatvertd` listens by default. Loopback only.
pub const DEFAULT_ADDR: &str = "127.0.0.1:7878";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Ping,
    ListHosts,
    ListVms,
    /// The operating systems that can be installed.
    ListImages,
    /// Start creating a VM; answered with [`Response::Job`].
    CreateVm(CreateVmRequest),
    /// Poll a creation job; answered with [`Response::JobState`].
    GetJob { id: String },
}

/// What the user chose when creating a VM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateVmRequest {
    pub image_id: String,
    pub name: String,
    pub disk_gib: u64,
    pub cpus: u32,
    pub memory_mib: u64,
}

/// Where a creation job is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum JobStatus {
    Downloading { done: u64, total: u64 },
    Verifying,
    Starting,
    Running { vm: Vm },
    Failed { message: String },
}

impl JobStatus {
    /// `Running` and `Failed` are final; a client can stop polling.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Failed { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Pong { version: String },
    Hosts { hosts: Vec<Host> },
    Vms { vms: Vec<Vm> },
    Images { images: Vec<ImageInfo> },
    Job { id: String },
    JobState { status: JobStatus },
    Error { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_status_wire_shape() {
        let json = serde_json::to_string(&JobStatus::Downloading { done: 1, total: 2 }).unwrap();
        assert_eq!(json, r#"{"state":"downloading","done":1,"total":2}"#);
        let back: JobStatus = serde_json::from_str(r#"{"state":"failed","message":"x"}"#).unwrap();
        assert_eq!(back, JobStatus::Failed { message: "x".into() });
    }

    #[test]
    fn create_request_roundtrips() {
        let req = Request::CreateVm(CreateVmRequest {
            image_id: "fedora-workstation".into(),
            name: "fedora".into(),
            disk_gib: 64,
            cpus: 4,
            memory_mib: 8192,
        });
        let json = serde_json::to_string(&req).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
        assert_eq!(
            serde_json::to_string(&Request::GetJob { id: "job-1".into() }).unwrap(),
            r#"{"type":"get_job","id":"job-1"}"#
        );
    }
}
