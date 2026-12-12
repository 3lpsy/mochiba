use std::fs;
use std::os::unix::fs::DirBuilderExt;

use deployer::{Bootstrap, DeployError};
use deployer_oci::{OciBootstrapSpec, OciTools};
use uuid::Uuid;

use crate::config::FirecrackerConfig;
use crate::layout::{MAX_BYO_ROOTFS_BYTES, MAX_KERNEL_BYTES, VmLayout, staging_dir};
use crate::seed::build_seed_ext4;

const WORKER_STATE_DIR: &str = "/var/lib/mochiba-worker";

impl FirecrackerConfig {
    pub(super) async fn prepare_assets(
        &self,
        id: Uuid,
        bootstrap: &Bootstrap,
        layout: &VmLayout,
    ) -> Result<(), DeployError> {
        let kernel_src = self.kernel_image_path.clone();
        let kernel_sha = self.kernel_image_sha256.clone();
        let kernel_staged = layout.kernel_staged_host.clone();
        tokio::task::spawn_blocking(move || match kernel_staged {
            Some(dest) => deployer_oci::copy_and_verify_regular(
                &kernel_src,
                &dest,
                kernel_sha.as_deref(),
                MAX_KERNEL_BYTES,
            ),
            None => deployer_oci::verify_regular_file(
                &kernel_src,
                kernel_sha.as_deref(),
                MAX_KERNEL_BYTES,
            ),
        })
        .await
        .map_err(|_| DeployError::Unavailable)??;

        let stage_root = staging_dir(&self.state_dir);
        if let Some(image) = &self.image {
            let work = stage_root.join(format!("{}-work", Bootstrap::machine_name(id)));
            let _ = deployer_oci::remove_dir_all_nofollow(&work);
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&work)
                .map_err(|_| DeployError::Unavailable)?;
            let machine_name = Bootstrap::machine_name(id);
            let init_script = bootstrap.oci_init_script(id, WORKER_STATE_DIR)?;
            let spec = OciBootstrapSpec {
                machine_name: &machine_name,
                init_script: &init_script,
                bootstrap,
                dns_servers: self.dns_servers(),
            };
            let tools = OciTools {
                oras_bin: self.oras_bin(),
                mkfs_ext4_bin: self.mkfs_ext4_bin(),
            };
            let res = deployer_oci::prepare_oci_ext4(
                image,
                &work,
                &layout.rootfs_host,
                self.effective_rootfs_size_mib(),
                &spec,
                &tools,
            )
            .await;
            let _ = deployer_oci::remove_dir_all_nofollow(&work);
            res?;
        } else {
            let rootfs_src = self.rootfs_image_path.clone().ok_or(DeployError::Invalid)?;
            let rootfs_sha = self.rootfs_image_sha256.clone();
            let rootfs_dst = layout.rootfs_host.clone();
            tokio::task::spawn_blocking(move || {
                deployer_oci::copy_and_verify_regular(
                    &rootfs_src,
                    &rootfs_dst,
                    rootfs_sha.as_deref(),
                    MAX_BYO_ROOTFS_BYTES,
                )
            })
            .await
            .map_err(|_| DeployError::Unavailable)??;

            build_seed_ext4(
                &stage_root,
                &layout.seed_host,
                id,
                bootstrap,
                self.dns_servers(),
                &self.mkfs_ext4_bin(),
            )
            .await?;
        }

        if let Some(jailer) = &self.jailer {
            layout.apply_jail_ownership(jailer, !self.is_oci_mode())?;
        }
        Ok(())
    }
}
