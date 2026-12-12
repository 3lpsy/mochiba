use super::{super::model::Result, tls::Identity};
use http_body_util::Full;
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::Notify,
    task::{JoinHandle, JoinSet},
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{AlertDescription, Error},
};

#[derive(Clone, Default)]
pub struct TlsCounts {
    pub accepted: u32,
    pub completed: u32,
    pub certificate_alerts: u32,
    pub other_failures: u32,
}
pub struct Server {
    pub origin: String,
    pub tls: Arc<Mutex<TlsCounts>>,
    shutdown: Arc<Notify>,
    task: Option<JoinHandle<Result>>,
    closed: bool,
}

impl Server {
    pub async fn start<H, F>(identity: &Identity, handler: H) -> Result<Self>
    where
        H: Fn(Request<Incoming>) -> F + Send + Sync + 'static,
        F: Future<Output = Result<Response<Full<Bytes>>>> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("https://localhost:{}", listener.local_addr()?.port());
        let tls = Arc::new(Mutex::new(TlsCounts::default()));
        let counts = tls.clone();
        let acceptor = TlsAcceptor::from(identity.config.clone());
        let shutdown = Arc::new(Notify::new());
        let stop = shutdown.clone();
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            let mut connections: JoinSet<Result> = JoinSet::new();
            loop {
                tokio::select! {
                    ()=stop.notified()=>break,
                    result=connections.join_next(),if !connections.is_empty()=>{result.ok_or("missing owned TLS connection")???;},
                    accepted=listener.accept()=>{
                        let(socket,peer)=accepted?;if !peer.ip().is_loopback(){return Err("loopback TLS peer required".into());}
                        if connections.len()>=64{return Err("owned TLS connection bound exceeded".into());}
                        let acceptor=acceptor.clone();let counts=counts.clone();let handler=handler.clone();
                        { let mut c=counts.lock().map_err(|_|"TLS counters poisoned")?;c.accepted=c.accepted.saturating_add(1).min(65_535); }
                        connections.spawn(async move {
                            let stream=match tokio::time::timeout(Duration::from_secs(5),acceptor.accept(socket)).await {
                                Ok(Ok(stream))=>{let mut c=counts.lock().map_err(|_|"TLS counters poisoned")?;c.completed=c.completed.saturating_add(1).min(65_535);stream},
                                Ok(Err(error))=>{let certificate=matches!(error.get_ref().and_then(|error|error.downcast_ref::<Error>()),Some(Error::AlertReceived(AlertDescription::UnknownCA|AlertDescription::BadCertificate|AlertDescription::CertificateUnknown)));let mut c=counts.lock().map_err(|_|"TLS counters poisoned")?;if certificate{c.certificate_alerts=c.certificate_alerts.saturating_add(1).min(65_535);}else{c.other_failures=c.other_failures.saturating_add(1).min(65_535);}return Ok(());},
                                Err(_)=>{let mut c=counts.lock().map_err(|_|"TLS counters poisoned")?;c.other_failures=c.other_failures.saturating_add(1).min(65_535);return Ok(());}
                            };
                            let service=service_fn(move|request|handler(request));
                            let served=tokio::time::timeout(Duration::from_secs(15),http1::Builder::new().keep_alive(false).serve_connection(TokioIo::new(stream),service)).await;
                            // A navigating browser aborts its in-flight requests; that ends one connection, never
                            // the listener. Handlers record their own failures, and the collector refuses any count.
                            if !matches!(served,Ok(Ok(()))){let mut c=counts.lock().map_err(|_|"TLS counters poisoned")?;c.other_failures=c.other_failures.saturating_add(1).min(65_535);}
                            Ok(())
                        });
                    }
                }
            }
            while let Some(result) = connections.join_next().await {
                result??;
            }
            Ok(())
        });
        Ok(Self {
            origin,
            tls,
            shutdown,
            task: Some(task),
            closed: false,
        })
    }
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    pub async fn close(&mut self) -> Result {
        if self.task.is_none() {
            return if self.closed {
                Ok(())
            } else {
                Err("owned TLS server previously failed to close".into())
            };
        }
        self.shutdown.notify_one();
        if let Some(mut task) = self.task.take() {
            if let Ok(result) = tokio::time::timeout(Duration::from_secs(6), &mut task).await {
                result??;
            } else {
                task.abort();
                let _ = task.await;
                return Err("owned TLS server did not stop".into());
            }
        }
        self.closed = true;
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
