use gatehouse_wire::{ActorId, EditorOperation, RequestId, SessionId};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::mpsc;

#[derive(Clone)]
pub struct Lease {
    pub actor: ActorId,
    pub session: SessionId,
    pub machine: String,
    pub connection: RequestId,
    pub parent: orch_runtime::SecretString,
    pub capability: orch_runtime::SecretString,
    pub expires: u64,
}
pub struct Stream {
    pub lease: Arc<Lease>,
    pub output: mpsc::Sender<EditorOperation>,
}
#[derive(Default)]
pub struct EditorHub {
    pub leases: BTreeMap<String, Arc<Lease>>,
    pub streams: BTreeMap<RequestId, Stream>,
}
