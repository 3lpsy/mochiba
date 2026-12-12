use std::sync::Arc;

use gatehouse_wire::{RemoteAssetBlobQuery, SessionId};
use orch_assets::{AssetFetchError, AssetSource, RemoteAsset};
use orch_runtime::SecretString;

use crate::{ControlError, IdentityConnector};

/// Creates a session-bound remote asset source for mTLS blob delivery.
pub trait AssetSourceFactory: Send + Sync {
    fn for_session(&self, session_id: SessionId) -> Arc<dyn AssetSource>;
}

pub struct RemoteAssetSourceFactory {
    connector: Arc<IdentityConnector>,
}

impl RemoteAssetSourceFactory {
    pub fn new(connector: Arc<IdentityConnector>) -> Self {
        Self { connector }
    }
}

impl AssetSourceFactory for RemoteAssetSourceFactory {
    fn for_session(&self, session_id: SessionId) -> Arc<dyn AssetSource> {
        Arc::new(RemoteAssetClient {
            connector: Arc::clone(&self.connector),
            session_id,
        })
    }
}

struct RemoteAssetClient {
    connector: Arc<IdentityConnector>,
    session_id: SessionId,
}

impl AssetSource for RemoteAssetClient {
    fn fetch(
        &self,
        asset: &RemoteAsset,
        _credential: Option<&SecretString>,
        max_bytes: usize,
    ) -> Result<Vec<u8>, AssetFetchError> {
        let query = RemoteAssetBlobQuery {
            session_id: self.session_id,
            source_id: asset.source_id.clone(),
            revision: asset.revision.clone(),
            locator: asset.locator.clone(),
            sha256: asset.sha256.clone(),
        };
        // A dedicated thread supports the synchronous AssetSource boundary without nesting runtimes.
        let content = std::thread::scope(|threads| {
            threads
                .spawn(|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| AssetFetchError::Unavailable)?;
                    runtime.block_on(async {
                        self.connector
                            .download_remote_asset(&query)
                            .await
                            .map_err(|error| match error {
                                ControlError::Unauthorized => AssetFetchError::Denied,
                                ControlError::Invalid => AssetFetchError::Invalid,
                                _ => AssetFetchError::Unavailable,
                            })
                    })
                })
                .join()
                .map_err(|_| AssetFetchError::Unavailable)?
        })?;
        if content.len() > max_bytes {
            return Err(AssetFetchError::Invalid);
        }
        Ok(content)
    }
}
