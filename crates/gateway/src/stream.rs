use super::transport::status;
use crate::{checkpoints::CheckpointStream as _, state::MachineStream as _};
use futures_util::Stream;
use mochiba_editor::EditorStreams as _;
use mochiba_filesystem::FilesystemResult as _;
use mochiba_guards::MachineAccess as _;
use mochiba_preview::PreviewStreams as _;
use mochiba_session_events::SessionIngest as _;
use mochiba_state::now;
use mochiba_state::{Gatehouse, Machine, ServerError};
use mochiba_terminal::TerminalConnections as _;
use orch_control::{ClientMessage, Frame, ServerMessage};
use std::{pin::Pin, time::Duration};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::BoxFuture;
use tonic::{Request, Response, Status, Streaming};

pub(super) struct Connect(pub Gatehouse);
impl tonic::server::StreamingService<Frame> for Connect {
    type Response = Frame;
    type ResponseStream = Pin<Box<dyn Stream<Item = Result<Frame, Status>> + Send>>;
    type Future = BoxFuture<Response<Self::ResponseStream>, Status>;
    fn call(&mut self, request: Request<Streaming<Frame>>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let certificates = request
                .peer_certs()
                .ok_or_else(|| Status::unauthenticated("client certificate required"))?;
            let verified = server
                .authority
                .verify_peer(
                    certificates
                        .first()
                        .ok_or_else(|| Status::unauthenticated("client certificate required"))?
                        .as_ref(),
                    now(),
                )
                .map_err(|_| Status::unauthenticated("invalid machine identity"))?;
            let machine_id = verified.binding.orchestrator_id.to_string();
            let (_, machine): (_, Machine) = server
                .document("machines", &machine_id)
                .await
                .map_err(status)?;
            if machine.is_revoked
                || machine.fingerprint != verified.fingerprint_sha256
                || machine.profile_id != verified.binding.profile_id
            {
                return Err(Status::permission_denied("revoked machine identity"));
            }
            let mut input = request.into_inner();
            let hello = tokio::time::timeout(Duration::from_secs(10), input.message())
                .await
                .map_err(|_| Status::deadline_exceeded("hello required"))??
                .ok_or_else(|| Status::invalid_argument("hello required"))?;
            let message = decode(&hello).map_err(status)?;
            let ClientMessage::Hello {
                heartbeat,
                acknowledged_assignment,
                runtime_epoch,
            } = message
            else {
                return Err(Status::invalid_argument("hello required"));
            };
            let connection = gatehouse_wire::RequestId::new();
            let acknowledged_assignment = server
                .accept_hello(
                    &machine_id,
                    &verified.fingerprint_sha256,
                    connection,
                    heartbeat,
                    acknowledged_assignment,
                    runtime_epoch,
                )
                .await
                .map_err(status)?;
            let (send, receive) = mpsc::channel(16);
            let mut terminal_input = server.attach_terminals(&machine_id, connection).await;
            let mut egress_control = server.egress_control.subscribe(&machine_id);
            tokio::spawn(async move {
                let result = connected(
                    &server,
                    StreamIdentity {
                        id: machine_id.clone(),
                        connection,
                        certificate_expiry: verified.expires_at_unix_seconds,
                    },
                    acknowledged_assignment,
                    &mut input,
                    &send,
                    &mut terminal_input,
                    &mut egress_control,
                )
                .await;
                server.egress_control.unsubscribe(&machine_id);
                server.disconnect_previews(&machine_id, connection).await;
                server.disconnect_terminals(&machine_id, connection).await;
                if let Err(error) = result {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(10),
                        send.send(Err(status(error))),
                    )
                    .await;
                }
                let mut connections = server.connections.lock().await;
                if connections.get(&machine_id) == Some(&connection) {
                    connections.remove(&machine_id);
                }
            });
            Ok(Response::new(
                Box::pin(ReceiverStream::new(receive)) as Self::ResponseStream
            ))
        })
    }
}
async fn connected(
    server: &Gatehouse,
    identity: StreamIdentity,
    mut sent: u64,
    input: &mut Streaming<Frame>,
    output: &mpsc::Sender<Result<Frame, Status>>,
    terminal_input: &mut mpsc::Receiver<ServerMessage>,
    egress_control: &mut mpsc::Receiver<mochiba_state::egress::EgressControlMessage>,
) -> Result<(), ServerError> {
    let id = identity.id.as_str();
    let connection = identity.connection;
    let certificate_expiry = identity.certificate_expiry;
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut upload = None;
    let mut last_message = std::time::Instant::now();
    loop {
        tokio::select! {
            _=tick.tick()=>{
                if upload.as_ref().is_some_and(super::checkpoints::Upload::is_expired) {return Err(ServerError::Unavailable)}
                let (_,machine):(_,Machine)=server.document("machines",id).await?;
                if server.connections.lock().await.get(id)!=Some(&connection) || certificate_expiry<=now(){return Err(ServerError::Forbidden)}
                if machine.connection_id!=Some(connection){return Err(ServerError::Forbidden)}
                if machine.is_revoked || machine.is_draining || machine.expires_at<=now() || certificate_expiry<=now(){send(output,ServerMessage::Drain).await?;return Ok(())}
                server.ensure_connection(&machine,connection).await?;
                server.expire_terminals(id,connection).await;
                if last_message.elapsed()>Duration::from_secs(90){return Err(ServerError::Unavailable)}
                let batch_end=machine.next_assignment.min(sent.saturating_add(16));
                while sent<batch_end {
                    let (_,current):(_,Machine)=server.document("machines",id).await?;
                    server.ensure_connection(&current,connection).await?;
                    if certificate_expiry<=now(){return Err(ServerError::Forbidden)}
                    let (_,assignment):(_,ServerMessage)=server.document("assignments",&format!("{id}-{:020}",sent+1)).await?;
                    server.send_checkpoint_assignment(output, &identity, assignment).await?;sent+=1;
                }
            }
            Some(command)=terminal_input.recv()=>{let (_,machine):(_,Machine)=server.document("machines",id).await?;server.ensure_connection(&machine,connection).await?;if certificate_expiry<=now(){return Err(ServerError::Forbidden)}send(output,command).await?;},
            Some(egress_cmd)=egress_control.recv()=>{
                let (_,machine):(_,Machine)=server.document("machines",id).await?;
                server.ensure_connection(&machine,connection).await?;
                if certificate_expiry<=now(){return Err(ServerError::Forbidden)}
                send(output,egress_cmd.into_server_message()).await?;
            },
            incoming=input.message()=>{
                let Some(frame)=incoming.map_err(|_|ServerError::Unavailable)? else{return Ok(())};
                if server.connections.lock().await.get(id)!=Some(&connection) || certificate_expiry<=now(){return Err(ServerError::Forbidden)}
                last_message=std::time::Instant::now();
                let Some(message) = server.receive_checkpoint_frame(&identity, &frame, &mut upload).await? else {continue};
                match message.message {
                    ClientMessage::Editor(event)=>server.editor_event(id,connection,event).await?,
                    ClientMessage::Tunnel(event)=>server.tunnel_event(id,connection,event).await?,
                    ClientMessage::Terminal(envelope)=>server.terminal_event(id,connection,envelope).await?,
                    ClientMessage::Heartbeat(heartbeat)=>server.heartbeat(id,connection,heartbeat).await?,
                    ClientMessage::AssignmentResult{sequence,is_success,failure}=>gatehouse_trace_context::operation_result(gatehouse_trace_context::Operation::SessionReport,server.assignment_result(id,connection,sequence,is_success,failure)).await?,
                    ClientMessage::FilesystemResult{sequence,request_id,outcome}=>gatehouse_trace_context::operation_result(gatehouse_trace_context::Operation::SessionReport,server.accept_filesystem_result(id,connection,sequence,request_id,outcome)).await?,
                    ClientMessage::TurnCheckpoint{sequence,envelope,workspace}=>{
                        // One unit per turn; single events stream too often to be worth a trace each.
                        let session_id=envelope.session_id.to_string();
                        let acknowledged=gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::SessionReport).with_session(&session_id).run_result(server.ingest_checkpoint(id,connection,sequence,envelope,Some(workspace))).await?;
                        send(output,ServerMessage::AcknowledgeEvents{through_sequence:acknowledged}).await?;
                    }
                    ClientMessage::Event{sequence,envelope}=>{
                        let acknowledged=server.ingest(id,connection,sequence,envelope).await?;
                        send(output,ServerMessage::AcknowledgeEvents{through_sequence:acknowledged}).await?;
                    }
                    ClientMessage::EgressTrafficBatch{session_id,events,dropped}=>{
                        ingest_egress_traffic_batch(server,id,session_id,events,dropped).await?;
                    }
                    ClientMessage::Hello{..}=>return Err(ServerError::Invalid),
                }
            }
            ()=output.closed()=>return Ok(()),
        }
    }
}
pub(super) fn decode(frame: &Frame) -> Result<ClientMessage, ServerError> {
    let message: ClientMessage = frame.decode().map_err(|_| ServerError::Invalid)?;
    message.ensure_valid().map_err(|_| ServerError::Invalid)?;
    Ok(message)
}
pub(super) async fn send(
    output: &mpsc::Sender<Result<Frame, Status>>,
    message: ServerMessage,
) -> Result<(), ServerError> {
    send_frame(
        output,
        Frame::message(&message).map_err(|_| ServerError::Invalid)?,
    )
    .await
}
pub(super) async fn send_frame(
    output: &mpsc::Sender<Result<Frame, Status>>,
    frame: Frame,
) -> Result<(), ServerError> {
    tokio::time::timeout(Duration::from_secs(10), output.send(Ok(frame)))
        .await
        .map_err(|_| ServerError::Unavailable)?
        .map_err(|_| ServerError::Unavailable)
}

pub struct StreamIdentity {
    pub id: String,
    pub connection: gatehouse_wire::RequestId,
    pub certificate_expiry: u64,
}

async fn ingest_egress_traffic_batch(
    server: &Gatehouse,
    machine_id: &str,
    session_id: gatehouse_wire::SessionId,
    events: Vec<gatehouse_wire::EgressTrafficEvent>,
    dropped: u64,
) -> Result<(), ServerError> {
    use gatehouse_wire::EnsureValid as _;
    let (_, session): (_, mochiba_state::SessionRecord) = server
        .document("sessions", &session_id.to_string())
        .await
        .map_err(|_| ServerError::Forbidden)?;
    if session.machine_id != machine_id {
        return Err(ServerError::Forbidden);
    }
    if dropped > 0 {
        tracing::debug!(machine_id, %session_id, dropped, "orchestrator reported dropped egress telemetry");
    }
    for event in events {
        if event.session_id != session_id || event.ensure_valid().is_err() {
            tracing::warn!(
                machine_id,
                %session_id,
                "dropping invalid egress telemetry event from worker"
            );
            continue;
        }
        server
            .egress_traffic
            .register_session_machine(session_id, machine_id.to_owned());
        server.record_egress_event(event).await;
    }
    Ok(())
}
