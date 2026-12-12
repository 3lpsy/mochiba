use std::path::Path;

use deployer::{Bootstrap, DeployError};
use uuid::Uuid;

use crate::LibvirtConfig;
use crate::config::is_ascii_control_present;

pub(super) const METADATA_NS: &str = "https://mochiba.dev/ns/libvirt";

/// Build a hardened libvirt domain XML definition for either `disk_blob` or OCI direct-boot mode.
pub(super) fn definition(
    config: &LibvirtConfig,
    id: Uuid,
    directory: &Path,
) -> Result<String, DeployError> {
    let name = Bootstrap::machine_name(id);
    let disk = escape_path(&directory.join("worker.qcow2"))?;
    let parent_dir = escape_path(&config.directory)?;
    let network = escape_xml(&config.network)?;
    let filter_xml = match &config.nwfilter {
        Some(filter) => format!(r#"<filterref filter="{}"/>"#, escape_xml(filter)?),
        None => String::new(),
    };

    let (os_xml, extra_disk_xml) = if config.is_oci_mode() {
        let kernel = escape_path(config.kernel_path.as_deref().ok_or(DeployError::Invalid)?)?;
        let initrd_xml = match config.initrd_path.as_deref() {
            Some(path) => format!("<initrd>{}</initrd>", escape_path(path)?),
            None => String::new(),
        };
        let cmdline = escape_xml(config.effective_cmdline())?;
        (
            format!(
                "<os><type>hvm</type><kernel>{kernel}</kernel>{initrd_xml}<cmdline>{cmdline}</cmdline></os>"
            ),
            String::new(),
        )
    } else {
        let seed = escape_path(&directory.join("seed.iso"))?;
        (
            r#"<os><type>hvm</type><boot dev="hd"/></os>"#.to_owned(),
            format!(
                r#"<disk type="file" device="cdrom"><driver name="qemu" type="raw"/><source file="{seed}"/><target dev="sda" bus="sata"/><readonly/></disk>"#
            ),
        )
    };

    Ok(format!(
        r#"<domain type="kvm"><name>{name}</name><uuid>{id}</uuid><metadata><mochiba:lease xmlns:mochiba="{METADATA_NS}" id="{id}" dir="{parent_dir}"/></metadata><memory unit="MiB">{memory}</memory><vcpu>{cpus}</vcpu>{os_xml}<features><acpi/></features><on_poweroff>destroy</on_poweroff><on_reboot>restart</on_reboot><on_crash>destroy</on_crash><devices><disk type="file" device="disk"><driver name="qemu" type="qcow2"/><source file="{disk}"/><target dev="vda" bus="virtio"/></disk>{extra_disk_xml}<interface type="network"><source network="{network}"/><model type="virtio"/>{filter_xml}</interface><console type="pty"/></devices></domain>"#,
        memory = config.memory_mib,
        cpus = config.vcpus,
    ))
}

/// Extract the unescaped `dir` attribute from `virsh metadata` XML if present.
pub(super) fn parse_lease_directory(xml: &str) -> Option<String> {
    let start = xml.find("dir=\"")? + "dir=\"".len();
    let rest = &xml[start..];
    let end = rest.find('"')?;
    Some(unescape_xml(&rest[..end]))
}

fn escape_path(path: &Path) -> Result<String, DeployError> {
    let text = path.to_str().ok_or(DeployError::Invalid)?;
    escape_xml(text)
}

fn escape_xml(value: &str) -> Result<String, DeployError> {
    if is_ascii_control_present(value) {
        return Err(DeployError::Invalid);
    }
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            other => escaped.push(other),
        }
    }
    Ok(escaped)
}

fn unescape_xml(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
