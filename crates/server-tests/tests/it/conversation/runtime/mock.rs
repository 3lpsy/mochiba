use super::assignments::{command, filesystem, start};
use gatehouse_wire::*;
use mochiba_filesystem::FilesystemResult;
use mochiba_gateway::MachineStream;
use mochiba_state::{Gatehouse, Machine};
use orch_control::ServerMessage;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::{Mutex, watch};

pub(crate) struct MockRuntime {
    pub files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    pub suspended: Arc<Mutex<BTreeMap<SessionId, bool>>>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}
impl MockRuntime {
    pub fn launch(
        server: Gatehouse,
        connection: RequestId,
        fail_harness: Option<HarnessKind>,
    ) -> Self {
        let files = Arc::new(Mutex::new(BTreeMap::new()));
        let suspended = Arc::new(Mutex::new(BTreeMap::new()));
        let (stop, mut shutdown) = watch::channel(false);
        let task_files = files.clone();
        let task_suspended = suspended.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! { _ = shutdown.changed() => return, () = tokio::time::sleep(std::time::Duration::from_millis(5)) => {} }
                let (_, machine): (_, Machine) =
                    server.document("machines", "switch-machine").await.unwrap();
                let sequence = machine.acknowledged_assignment + 1;
                let Some(row) = server
                    .store
                    .get("assignments", &format!("switch-machine-{sequence:020}"))
                    .await
                    .unwrap()
                else {
                    continue;
                };
                match serde_json::from_value::<ServerMessage>(row.value).unwrap() {
                    ServerMessage::Start {
                        envelope,
                        workspace_from,
                        ..
                    } => {
                        start(
                            &server,
                            connection,
                            sequence,
                            &envelope,
                            workspace_from,
                            fail_harness,
                            &task_suspended,
                        )
                        .await;
                    }
                    ServerMessage::SessionLifecycle {
                        session_id,
                        is_suspended,
                        ..
                    } => {
                        let mut state = task_suspended.lock().await;
                        if !is_suspended {
                            assert!(
                                !state
                                    .iter()
                                    .any(|(id, paused)| *id != session_id && !paused)
                            );
                        }
                        state.insert(session_id, is_suspended);
                        server
                            .assignment_result("switch-machine", connection, sequence, true, None)
                            .await
                            .unwrap();
                    }
                    ServerMessage::Filesystem { request, .. } => {
                        let outcome = filesystem(&task_files, &request).await;
                        server
                            .accept_filesystem_result(
                                "switch-machine",
                                connection,
                                sequence,
                                request.request_id,
                                outcome,
                            )
                            .await
                            .unwrap();
                    }
                    ServerMessage::Command { envelope, .. } => {
                        command(&server, connection, sequence, envelope, &task_suspended).await;
                    }
                    _ => panic!("unexpected assignment"),
                }
            }
        });
        Self {
            files,
            suspended,
            stop,
            task,
        }
    }
    pub async fn close(self) {
        let _ = self.stop.send(true);
        self.task.await.unwrap();
    }
}
