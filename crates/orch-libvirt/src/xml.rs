use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use orch_runtime::{Mount, NetworkPolicy, RuntimeError};
use uuid::Uuid;

use crate::config::ImageSourceMode;
use crate::supervisor::SupervisorEndpoint;

pub(crate) struct DomainXmlSpec<'a> {
    pub domain_name: &'a str,
    pub domain_uuid: Uuid,
    pub vcpus: u16,
    pub memory_kib: u64,
    pub disk_path: &'a Path,
    pub seed_iso_path: Option<&'a Path>,
    pub image_source: &'a ImageSourceMode,
    pub network_policy: NetworkPolicy,
    pub network_name: &'a str,
    pub nwfilter: Option<&'a str>,
    pub mounts: &'a [Mount],
    pub supervisor: &'a SupervisorEndpoint,
}

pub(crate) fn build_domain_xml(spec: &DomainXmlSpec<'_>) -> Result<String, RuntimeError> {
    let name = escape_xml(spec.domain_name, "domain_name")?;
    let disk = escape_path(spec.disk_path, "disk_path")?;
    let image_mode = match spec.image_source {
        ImageSourceMode::OciContainer { .. } => "oci_container",
        ImageSourceMode::VmDisk { .. } => "vm_disk",
    };

    let mut xml = String::with_capacity(2_048);
    let _ = write!(
        xml,
        r#"<domain type="kvm"><name>{name}</name><uuid>{uuid}</uuid>"#,
        uuid = spec.domain_uuid
    );
    let _ = write!(
        xml,
        r#"<metadata><gatehouse:session xmlns:gatehouse="https://gatehouse.invalid/ns/libvirt/1" domain_name="{name}" uuid="{uuid}" image_mode="{image_mode}"/></metadata>"#,
        uuid = spec.domain_uuid
    );
    let _ = write!(
        xml,
        r#"<memory unit="KiB">{mem}</memory><currentMemory unit="KiB">{mem}</currentMemory><vcpu placement="static">{vcpus}</vcpu>"#,
        mem = spec.memory_kib,
        vcpus = spec.vcpus
    );
    write_os_section(&mut xml, spec.image_source)?;
    xml.push_str(
        r"<features><acpi/></features><on_poweroff>destroy</on_poweroff><on_reboot>destroy</on_reboot><on_crash>destroy</on_crash><devices>",
    );
    let _ = write!(
        xml,
        r#"<disk type="file" device="disk"><driver name="qemu" type="qcow2"/><source file="{disk}"/><target dev="vda" bus="virtio"/></disk>"#
    );
    if let Some(seed_path) = spec.seed_iso_path {
        let seed = escape_path(seed_path, "seed_iso_path")?;
        let _ = write!(
            xml,
            r#"<disk type="file" device="cdrom"><driver name="qemu" type="raw"/><source file="{seed}"/><target dev="sda" bus="sata"/><readonly/></disk>"#
        );
    }
    write_mounts(&mut xml, spec.mounts)?;
    write_network(
        &mut xml,
        spec.network_policy,
        spec.network_name,
        spec.nwfilter,
    )?;
    write_supervisor_device(&mut xml, spec.supervisor)?;
    xml.push_str(r#"<serial type="pty"/><console type="pty"/></devices></domain>"#);
    Ok(xml)
}

/// Canonicalize mount sources, verify directories, and reject host runtime/socket paths.
pub(crate) fn validate_and_canonicalize_mounts(
    mounts: &[Mount],
) -> Result<Vec<PathBuf>, RuntimeError> {
    let mut canonical_sources = Vec::with_capacity(mounts.len());
    for mount in mounts {
        if is_forbidden_host_path(&mount.source) || is_forbidden_host_path(&mount.target) {
            return Err(RuntimeError::invalid(
                "mounts",
                "hypervisor, runtime, and container-engine paths must never enter a guest VM",
            ));
        }
        let canonical = fs::canonicalize(&mount.source)
            .map_err(|error| RuntimeError::io("canonicalize libvirt mount source", error))?;
        if !canonical.is_dir() {
            return Err(RuntimeError::invalid(
                "mounts.source",
                "libvirt shared mounts must be directories",
            ));
        }
        if is_forbidden_host_path(&canonical) {
            return Err(RuntimeError::invalid(
                "mounts",
                "resolved mount source points to a forbidden host runtime or socket directory",
            ));
        }
        canonical_sources.push(canonical);
    }
    Ok(canonical_sources)
}

fn write_os_section(xml: &mut String, source: &ImageSourceMode) -> Result<(), RuntimeError> {
    match source {
        ImageSourceMode::OciContainer {
            kernel_path,
            initrd_path,
            kernel_cmdline,
            ..
        } => {
            let kernel = escape_path(kernel_path, "kernel_path")?;
            let cmdline = escape_xml(kernel_cmdline, "kernel_cmdline")?;
            let _ = write!(xml, r"<os><type>hvm</type><kernel>{kernel}</kernel>");
            if let Some(initrd) = initrd_path {
                let initrd = escape_path(initrd, "initrd_path")?;
                let _ = write!(xml, r"<initrd>{initrd}</initrd>");
            }
            let _ = write!(xml, r"<cmdline>{cmdline}</cmdline></os>");
        }
        ImageSourceMode::VmDisk { .. } => {
            xml.push_str(r#"<os><type>hvm</type><boot dev="hd"/></os>"#);
        }
    }
    Ok(())
}

fn write_mounts(xml: &mut String, mounts: &[Mount]) -> Result<(), RuntimeError> {
    let sources = validate_and_canonicalize_mounts(mounts)?;
    for (index, (mount, canonical_source)) in mounts.iter().zip(sources.iter()).enumerate() {
        let source = escape_path(canonical_source, "mounts.source")?;
        let readonly = if mount.is_read_only {
            "<readonly/>"
        } else {
            ""
        };
        let _ = write!(
            xml,
            r#"<filesystem type="mount" accessmode="mapped"><source dir="{source}"/><target dir="gatehouse-mount-{index}"/>{readonly}</filesystem>"#
        );
    }
    Ok(())
}

fn write_network(
    xml: &mut String,
    policy: NetworkPolicy,
    network_name: &str,
    nwfilter: Option<&str>,
) -> Result<(), RuntimeError> {
    match policy {
        NetworkPolicy::None => Ok(()),
        NetworkPolicy::Loopback => Err(RuntimeError::Unsupported(
            "libvirt unsupported network policy",
        )),
        NetworkPolicy::Policy if nwfilter.is_none() => Err(RuntimeError::Unsupported(
            "libvirt policy network requires a managed nwfilter",
        )),
        NetworkPolicy::Outbound | NetworkPolicy::Policy => {
            let network = escape_xml(network_name, "network")?;
            let _ = write!(
                xml,
                r#"<interface type="network"><source network="{network}"/><model type="virtio"/>"#
            );
            if let Some(filter) = nwfilter {
                let filter = escape_xml(filter, "nwfilter")?;
                let _ = write!(xml, r#"<filterref filter="{filter}"/>"#);
            }
            xml.push_str("</interface>");
            Ok(())
        }
    }
}

fn write_supervisor_device(
    xml: &mut String,
    supervisor: &SupervisorEndpoint,
) -> Result<(), RuntimeError> {
    match supervisor {
        SupervisorEndpoint::VirtioSerial { socket_path } => {
            let path = escape_path(socket_path, "supervisor_socket_path")?;
            let _ = write!(
                xml,
                r#"<controller type="virtio-serial" index="0"/><channel type="unix"><source mode="bind" path="{path}"/><target type="virtio" name="org.gatehouse.supervisor.0"/></channel>"#
            );
        }
        SupervisorEndpoint::Vsock { cid, .. } => {
            let _ = write!(
                xml,
                r#"<vsock model="virtio"><cid auto="no" address="{cid}"/></vsock>"#
            );
        }
    }
    Ok(())
}

fn is_forbidden_host_path(path: &Path) -> bool {
    const FORBIDDEN_ROOTS: &[&str] = &["/", "/run", "/var/run", "/dev", "/proc", "/sys"];
    const FORBIDDEN_PREFIXES: &[&str] = &[
        "/run/libvirt",
        "/var/run/libvirt",
        "/run/podman",
        "/var/run/podman",
        "/run/docker",
        "/var/run/docker",
    ];
    const FORBIDDEN_SOCKETS: &[&str] = &[
        "docker.sock",
        "podman.sock",
        "containerd.sock",
        "libvirt-sock",
        "libvirt-sock-ro",
        "virtqemud-sock",
        "virtqemud-sock-ro",
    ];
    path.to_str().is_some_and(|s| FORBIDDEN_ROOTS.contains(&s))
        || FORBIDDEN_PREFIXES.iter().any(|p| path.starts_with(p))
        || path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| FORBIDDEN_SOCKETS.contains(&n))
}

fn escape_path(path: &Path, field: &'static str) -> Result<String, RuntimeError> {
    let text = path
        .to_str()
        .ok_or_else(|| RuntimeError::invalid(field, "must be valid UTF-8"))?;
    escape_xml(text, field)
}

pub(crate) fn escape_xml(value: &str, field: &'static str) -> Result<String, RuntimeError> {
    if value.chars().any(char::is_control) {
        return Err(RuntimeError::invalid(
            field,
            "contains control characters disallowed in libvirt XML",
        ));
    }
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    Ok(escaped)
}
