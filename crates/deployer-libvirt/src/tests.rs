use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use deployer::{Backend, Bootstrap, DeployError};
use tempfile::tempdir;
use uuid::Uuid;

use crate::config::{DEFAULT_KERNEL_CMDLINE, LibvirtConfig, LibvirtTools};
use crate::domain;

const SAMPLE_DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn blob_config(directory: PathBuf) -> LibvirtConfig {
    LibvirtConfig {
        disk_blob: Some(format!(
            "registry.example.invalid/gatehouse/vm@sha256:{SAMPLE_DIGEST}"
        )),
        image: None,
        kernel_path: None,
        kernel_sha256: None,
        initrd_path: None,
        kernel_cmdline: None,
        disk_mib: None,
        nwfilter: None,
        connection: "qemu:///system".to_owned(),
        network: "default".to_owned(),
        directory,
        vcpus: 2,
        memory_mib: 2048,
        tools: LibvirtTools::default(),
    }
}

fn oci_config(directory: PathBuf) -> LibvirtConfig {
    LibvirtConfig {
        disk_blob: None,
        image: Some(format!(
            "registry.example.invalid/gatehouse/worker@sha256:{SAMPLE_DIGEST}"
        )),
        kernel_path: Some(PathBuf::from("/var/lib/mochiba/vmlinux")),
        kernel_sha256: Some(SAMPLE_DIGEST.to_owned()),
        initrd_path: Some(PathBuf::from("/var/lib/mochiba/initrd.img")),
        kernel_cmdline: None,
        disk_mib: Some(4096),
        nwfilter: Some("clean-traffic".to_owned()),
        connection: "qemu+unix:///system".to_owned(),
        network: "workers-net".to_owned(),
        directory,
        vcpus: 4,
        memory_mib: 4096,
        tools: LibvirtTools::default(),
    }
}

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gatehouse.example.invalid".to_owned(),
        server_ca: "-----BEGIN CERTIFICATE-----\nTEST\n-----END CERTIFICATE-----\n".to_owned(),
        token: "secret-bootstrap-token-for-libvirt-test".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".to_owned(),
    }
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn validate_accepts_disk_blob_and_rejects_oci_only_fields_in_blob_mode() {
    let base = blob_config(PathBuf::from("/var/lib/mochiba/vms"));
    assert!(base.validate().is_ok());

    for conn in [
        "qemu:///session",
        "qemu:///system",
        "qemu+unix:///session",
        "qemu+unix:///system",
    ] {
        let mut cfg = base.clone();
        cfg.connection = conn.to_owned();
        assert!(cfg.validate().is_ok(), "expected {conn} to be allowed");
    }
    let mut bad_conn = base.clone();
    bad_conn.connection = "qemu+ssh://host/system".to_owned();
    assert!(matches!(bad_conn.validate(), Err(DeployError::Invalid)));

    // Explicitly reject every OCI-only field when disk_blob is set.
    let mut with_kernel = base.clone();
    with_kernel.kernel_path = Some(PathBuf::from("/boot/vmlinux"));
    assert!(matches!(with_kernel.validate(), Err(DeployError::Invalid)));

    let mut with_sha = base.clone();
    with_sha.kernel_sha256 = Some(SAMPLE_DIGEST.to_owned());
    assert!(matches!(with_sha.validate(), Err(DeployError::Invalid)));

    let mut with_initrd = base.clone();
    with_initrd.initrd_path = Some(PathBuf::from("/boot/initrd"));
    assert!(matches!(with_initrd.validate(), Err(DeployError::Invalid)));

    let mut with_cmdline = base.clone();
    with_cmdline.kernel_cmdline = Some("console=ttyS0".to_owned());
    assert!(matches!(with_cmdline.validate(), Err(DeployError::Invalid)));

    let mut with_disk_mib = base.clone();
    with_disk_mib.disk_mib = Some(4096);
    assert!(matches!(
        with_disk_mib.validate(),
        Err(DeployError::Invalid)
    ));

    // Both or neither must be rejected.
    let mut both = base.clone();
    both.image = Some(format!(
        "registry.example.invalid/gatehouse/worker@sha256:{SAMPLE_DIGEST}"
    ));
    both.kernel_path = Some(PathBuf::from("/boot/vmlinux"));
    assert!(matches!(both.validate(), Err(DeployError::Invalid)));

    let mut neither = base;
    neither.disk_blob = None;
    assert!(matches!(neither.validate(), Err(DeployError::Invalid)));
}

#[test]
fn validate_checks_oci_mode_fields_and_nwfilter() {
    let base = oci_config(PathBuf::from("/var/lib/mochiba/vms"));
    assert!(base.validate().is_ok());

    let mut missing_kernel = base.clone();
    missing_kernel.kernel_path = None;
    assert!(matches!(
        missing_kernel.validate(),
        Err(DeployError::Invalid)
    ));

    let mut rel_kernel = base.clone();
    rel_kernel.kernel_path = Some(PathBuf::from("relative/vmlinux"));
    assert!(matches!(rel_kernel.validate(), Err(DeployError::Invalid)));

    let mut dotdot_initrd = base.clone();
    dotdot_initrd.initrd_path = Some(PathBuf::from("/var/lib/../etc/passwd"));
    assert!(matches!(
        dotdot_initrd.validate(),
        Err(DeployError::Invalid)
    ));

    let mut bad_sha = base.clone();
    bad_sha.kernel_sha256 = Some("not-hex".to_owned());
    assert!(matches!(bad_sha.validate(), Err(DeployError::Invalid)));

    let mut bad_cmdline_ctrl = base.clone();
    bad_cmdline_ctrl.kernel_cmdline = Some("console=ttyS0\ninit=/bin/sh".to_owned());
    assert!(matches!(
        bad_cmdline_ctrl.validate(),
        Err(DeployError::Invalid)
    ));

    let mut bad_cmdline_len = base.clone();
    bad_cmdline_len.kernel_cmdline = Some("a".repeat(2049));
    assert!(matches!(
        bad_cmdline_len.validate(),
        Err(DeployError::Invalid)
    ));

    let mut bad_disk_small = base.clone();
    bad_disk_small.disk_mib = Some(128);
    assert!(matches!(
        bad_disk_small.validate(),
        Err(DeployError::Invalid)
    ));

    let mut bad_disk_large = base.clone();
    bad_disk_large.disk_mib = Some(70_000);
    assert!(matches!(
        bad_disk_large.validate(),
        Err(DeployError::Invalid)
    ));

    let mut bad_nwfilter = base;
    bad_nwfilter.nwfilter = Some("bad filter!".to_owned());
    assert!(matches!(bad_nwfilter.validate(), Err(DeployError::Invalid)));
}

#[test]
fn domain_xml_supports_both_modes_nwfilter_and_escaping() {
    let id = Uuid::now_v7();
    let dir = Path::new("/var/lib/mochiba/vms/mochiba-test&'\"<>");

    // Disk blob mode includes HVM boot, seed.iso CDROM, metadata, lifecycle policies.
    let blob_cfg = blob_config(PathBuf::from("/var/lib/mochiba/vms"));
    let blob_xml = domain::definition(&blob_cfg, id, dir).unwrap();
    assert!(blob_xml.contains(&format!(
        r#"<metadata><mochiba:lease xmlns:mochiba="https://mochiba.dev/ns/libvirt" id="{id}" dir="/var/lib/mochiba/vms"/></metadata>"#
    )));
    assert!(blob_xml.contains("<on_poweroff>destroy</on_poweroff>"));
    assert!(blob_xml.contains("<on_crash>destroy</on_crash>"));
    assert!(blob_xml.contains(r#"<os><type>hvm</type><boot dev="hd"/></os>"#));
    assert!(blob_xml.contains("seed.iso"));
    assert!(blob_xml.contains("mochiba-test&amp;&apos;&quot;&lt;&gt;/worker.qcow2"));
    assert!(!blob_xml.contains("<filterref"));

    // OCI mode includes direct kernel, initrd, cmdline, nwfilter, and NO seed.iso.
    let oci_cfg = oci_config(PathBuf::from("/var/lib/mochiba/vms"));
    let oci_xml = domain::definition(&oci_cfg, id, Path::new("/var/lib/mochiba/vms/slot")).unwrap();
    assert!(oci_xml.contains("<kernel>/var/lib/mochiba/vmlinux</kernel>"));
    assert!(oci_xml.contains("<initrd>/var/lib/mochiba/initrd.img</initrd>"));
    assert!(oci_xml.contains(&format!("<cmdline>{DEFAULT_KERNEL_CMDLINE}</cmdline>")));
    assert!(oci_xml.contains(r#"<filterref filter="clean-traffic"/>"#));
    assert!(!oci_xml.contains("seed.iso"));

    // Control characters in cmdline must be rejected at XML generation time as well.
    let mut bad_ctrl = oci_cfg;
    bad_ctrl.kernel_cmdline = Some("root=/dev/vda\x07".to_owned());
    assert!(matches!(
        domain::definition(&bad_ctrl, id, Path::new("/var/lib/mochiba/vms/slot")),
        Err(DeployError::Invalid)
    ));
}

#[tokio::test]
async fn lifecycle_enforces_dir_perms_rollback_conflict_destroy_and_list_managed() {
    let root = tempdir().unwrap();
    let vm_dir = fs::canonicalize(root.path()).unwrap().join("vms");
    fs::create_dir(&vm_dir).unwrap();
    fs::set_permissions(&vm_dir, fs::Permissions::from_mode(0o755)).unwrap();

    let id_dir_only = Uuid::now_v7();
    let id_live = Uuid::now_v7();
    let id_foreign = Uuid::now_v7();

    // Directory with group/other write or bad mode: test 0o775 rejection first.
    fs::set_permissions(&vm_dir, fs::Permissions::from_mode(0o775)).unwrap();
    let mut cfg = blob_config(vm_dir.clone());
    assert!(matches!(
        cfg.list_managed().await,
        Err(DeployError::Invalid)
    ));

    // Fix mode to 0o700.
    fs::set_permissions(&vm_dir, fs::Permissions::from_mode(0o700)).unwrap();

    // Stateful mock virsh storing active domains in a file.
    let state_file = root.path().join("virsh-domains.txt");
    fs::write(
        &state_file,
        format!(
            "{id_live} {}\n{id_foreign} foreign-vm\n",
            Bootstrap::machine_name(id_live)
        ),
    )
    .unwrap();
    let mock_virsh = root.path().join("mock-virsh");
    write_exec(
        &mock_virsh,
        &format!(
            r#"#!/bin/sh
set -eu
STATE="{}"
shift 2 # --connect <uri>
CMD="$1"; shift
case "$CMD" in
  list)
    awk '{{print $1}}' "$STATE"
    ;;
  domname)
    awk -v id="$1" '$1 == id {{print $2; found=1}} END {{if (!found) exit 1}}' "$STATE"
    ;;
  destroy)
    # Simulate persistent domain still remaining until undefine.
    exit 0
    ;;
  undefine)
    grep -v "^$1 " "$STATE" > "$STATE.tmp" || true
    mv "$STATE.tmp" "$STATE"
    ;;
  create)
    exit 1
    ;;
  *)
    exit 1
    ;;
esac
"#,
            state_file.display()
        ),
    );
    cfg.tools.virsh = mock_virsh;

    // Create a managed slot directory on disk and an unrelated dir.
    fs::create_dir(vm_dir.join(Bootstrap::machine_name(id_dir_only))).unwrap();
    fs::create_dir(vm_dir.join("unrelated-dir")).unwrap();

    // list_managed returns union of disk slots and mochiba-* domains, excluding foreign-vm.
    let listed = cfg.list_managed().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&id_dir_only));
    assert!(listed.contains(&id_live));
    assert!(!listed.contains(&id_foreign));

    // Duplicate slot dir creation returns Conflict.
    assert!(matches!(
        cfg.provision(id_dir_only, &sample_bootstrap()).await,
        Err(DeployError::Conflict)
    ));

    // Foreign domain with matching UUID causes destroy() to refuse with Conflict.
    assert!(matches!(
        cfg.destroy(id_foreign).await,
        Err(DeployError::Conflict)
    ));

    // destroy() stops + undefines persistent domain and removes its slot directory.
    let live_slot = vm_dir.join(Bootstrap::machine_name(id_live));
    fs::create_dir(&live_slot).unwrap();
    cfg.destroy(id_live).await.unwrap();
    assert!(!live_slot.exists());
    // Idempotent second destroy succeeds.
    cfg.destroy(id_live).await.unwrap();

    // Failed provision rolls back slot directory cleanly.
    let fail_id = Uuid::now_v7();
    cfg.tools.oras = root.path().join("missing-oras");
    assert!(cfg.provision(fail_id, &sample_bootstrap()).await.is_err());
    assert!(!vm_dir.join(Bootstrap::machine_name(fail_id)).exists());
}

#[tokio::test]
async fn destroy_tolerates_vanishing_transient_domain_and_readonly_slot_dirs_and_scopes_metadata() {
    let root = tempdir().unwrap();
    let dir_a = fs::canonicalize(root.path()).unwrap().join("pool-a");
    let dir_b = fs::canonicalize(root.path()).unwrap().join("pool-b");
    fs::create_dir(&dir_a).unwrap();
    fs::create_dir(&dir_b).unwrap();
    fs::set_permissions(&dir_a, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&dir_b, fs::Permissions::from_mode(0o700)).unwrap();

    let vanishing_id = Uuid::now_v7();
    let other_pool_id = Uuid::now_v7();
    let list_calls = root.path().join("list-calls");
    fs::write(&list_calls, "").unwrap();

    let mock_virsh = root.path().join("mock-virsh");
    write_exec(
        &mock_virsh,
        &format!(
            r#"#!/bin/sh
set -eu
shift 2 # --connect <uri>
CMD="$1"; shift
case "$CMD" in
  list)
    printf 'x\n' >> "{calls}"
    COUNT=$(wc -l < "{calls}" | tr -d ' ')
    if [ "$COUNT" -eq 1 ]; then
      printf '{vanishing}\n'
    elif [ "$COUNT" -ge 3 ]; then
      printf '{other}\n'
    fi
    ;;
  domname)
    if [ "$1" = "{other}" ]; then
      printf '{other_name}\n'
    else
      exit 1
    fi
    ;;
  metadata)
    if [ "$1" = "{other}" ]; then
      printf '<mochiba:lease xmlns:mochiba="https://mochiba.dev/ns/libvirt" id="{other}" dir="{dir_b}"/>\n'
    else
      exit 1
    fi
    ;;
  *)
    exit 1
    ;;
esac
"#,
            calls = list_calls.display(),
            vanishing = vanishing_id,
            other = other_pool_id,
            other_name = Bootstrap::machine_name(other_pool_id),
            dir_b = dir_b.display(),
        ),
    );

    let mut cfg_a = blob_config(dir_a.clone());
    cfg_a.tools.virsh = mock_virsh.clone();

    // Create a slot with a read-only nested directory (0o500) to verify write-bit restoration.
    let ro_slot = dir_a.join(Bootstrap::machine_name(vanishing_id));
    let nested = ro_slot.join("oci-staging/var");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("token"), b"secret").unwrap();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o500)).unwrap();
    fs::set_permissions(
        ro_slot.join("oci-staging"),
        fs::Permissions::from_mode(0o500),
    )
    .unwrap();

    // Even though vanishing_id disappeared between list and domname, destroy succeeds and cleans up.
    cfg_a.destroy(vanishing_id).await.unwrap();
    assert!(!ro_slot.exists());

    // list_managed on pool-a ignores domains tagged with pool-b's directory.
    let listed_a = cfg_a.list_managed().await.unwrap();
    assert!(!listed_a.contains(&other_pool_id));

    let mut cfg_b = blob_config(dir_b);
    cfg_b.tools.virsh = mock_virsh;
    let listed_b = cfg_b.list_managed().await.unwrap();
    assert!(listed_b.contains(&other_pool_id));
}
