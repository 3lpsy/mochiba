use dioxus::prelude::*;
use gatehouse_webui_api::Profile;
use gatehouse_wire::{ExecutionTarget, NetworkAccess, SessionIdentity};

#[component]
pub(crate) fn ExecutionFields(mut value: Signal<Profile>) -> Element {
    let target = match &value.read().execution {
        ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        } => "local",
        ExecutionTarget::Firemage => "firemage",
        ExecutionTarget::Firecracker { .. } => "firecracker",
        ExecutionTarget::Local { .. } => "user",
        ExecutionTarget::Docker { .. } => "docker",
        ExecutionTarget::Podman { .. } => "podman",
        ExecutionTarget::Kubernetes { .. } => "kubernetes",
        ExecutionTarget::Libvirt { .. } => "libvirt",
        ExecutionTarget::Bwrap => "bwrap",
    };
    let min_id = u32::from(target == "kubernetes");
    rsx! {
        fieldset{class:"full choice-list",legend{"Execution target"}
            for (id,label,description) in [("local","Local process","Run as the orchestrator user."),("firemage","Firemage microVM","Run inside the enrolled Firemage guest."),("firecracker","Firecracker microVM","Run inside a dedicated Firecracker microVM."),("user","Dedicated user","Run under a separate Unix user."),("docker","Docker container","Run inside a Docker container."),("podman","Podman container","Run inside a Podman container."),("kubernetes","Kubernetes pod","Run inside a restricted Kubernetes pod."),("libvirt","libvirt / QEMU VM","Run inside a transient libvirt virtual machine."),("bwrap","Bubblewrap (bwrap)","Run inside a rootless Linux bubblewrap namespace sandbox.")] {
                label{class:"check choice-row",input{r#type:"radio",name:"execution-target",value:id,checked:target==id,onchange:move |_|value.write().execution=match id{"firemage"=>ExecutionTarget::Firemage,"firecracker"=>ExecutionTarget::Firecracker{image:None,uid:1000,gid:1000},"docker"=>ExecutionTarget::Docker{image:String::new(),uid:1000,gid:1000},"podman"=>ExecutionTarget::Podman{image:String::new(),uid:1000,gid:1000},"kubernetes"=>ExecutionTarget::Kubernetes{image:String::new(),uid:10001,gid:10001},"libvirt"=>ExecutionTarget::Libvirt{image:None,uid:1000,gid:1000},"bwrap"=>ExecutionTarget::Bwrap,"user"=>ExecutionTarget::Local{identity:SessionIdentity::Unix{uid:1000,gid:1000,supplementary_groups:vec![]}},_=>ExecutionTarget::Local{identity:SessionIdentity::Daemon}}}span{"{label}" small{"{description}"}}}
            }
        }
        if let ExecutionTarget::Docker{image,..}|ExecutionTarget::Podman{image,..}|ExecutionTarget::Kubernetes{image,..}=&value.read().execution {label{class:"full","Container image with sha256 digest" input{value:image.clone(),oninput:move |e|match &mut value.write().execution{ExecutionTarget::Docker{image,..}|ExecutionTarget::Podman{image,..}|ExecutionTarget::Kubernetes{image,..}=>*image=e.value(),ExecutionTarget::Local{..}|ExecutionTarget::Firemage|ExecutionTarget::Libvirt{..}|ExecutionTarget::Firecracker{..}|ExecutionTarget::Bwrap=>{}}}}}
        if let ExecutionTarget::Libvirt{image,..}=&value.read().execution {label{class:"full","OCI image or disk blob with sha256 digest (optional in VM disk mode)" input{value:image.clone().unwrap_or_default(),oninput:move |e|if let ExecutionTarget::Libvirt{image,..}=&mut value.write().execution{let v=e.value();*image=(!v.trim().is_empty()).then_some(v);}}}}
        if let ExecutionTarget::Firecracker{image,..}=&value.read().execution {label{class:"full","Optional OCI container image with sha256 digest (leave blank for orchestrator default or BYO drive)" input{value:image.clone().unwrap_or_default(),oninput:move |e|{let next=e.value();if let ExecutionTarget::Firecracker{image,..}=&mut value.write().execution{*image=(!next.trim().is_empty()).then_some(next);}}}}}
        if !matches!(target,"local"|"firemage"|"bwrap") {
            label{"User ID" input{r#type:"number",min:min_id,value:match &value.read().execution{ExecutionTarget::Docker{uid,..}|ExecutionTarget::Podman{uid,..}|ExecutionTarget::Kubernetes{uid,..}|ExecutionTarget::Libvirt{uid,..}|ExecutionTarget::Firecracker{uid,..}|ExecutionTarget::Local{identity:SessionIdentity::Unix{uid,..}}=>uid.to_string(),ExecutionTarget::Local{..}|ExecutionTarget::Firemage|ExecutionTarget::Bwrap=>String::new()},oninput:move |e|{if let Ok(n)=e.value().parse(){match &mut value.write().execution{ExecutionTarget::Docker{uid,..}|ExecutionTarget::Podman{uid,..}|ExecutionTarget::Kubernetes{uid,..}|ExecutionTarget::Libvirt{uid,..}|ExecutionTarget::Firecracker{uid,..}|ExecutionTarget::Local{identity:SessionIdentity::Unix{uid,..}}=>*uid=n,ExecutionTarget::Local{..}|ExecutionTarget::Firemage|ExecutionTarget::Bwrap=>{}}}}}}
            label{"Group ID" input{r#type:"number",min:min_id,value:match &value.read().execution{ExecutionTarget::Docker{gid,..}|ExecutionTarget::Podman{gid,..}|ExecutionTarget::Kubernetes{gid,..}|ExecutionTarget::Libvirt{gid,..}|ExecutionTarget::Firecracker{gid,..}|ExecutionTarget::Local{identity:SessionIdentity::Unix{gid,..}}=>gid.to_string(),ExecutionTarget::Local{..}|ExecutionTarget::Firemage|ExecutionTarget::Bwrap=>String::new()},oninput:move |e|{if let Ok(n)=e.value().parse(){match &mut value.write().execution{ExecutionTarget::Docker{gid,..}|ExecutionTarget::Podman{gid,..}|ExecutionTarget::Kubernetes{gid,..}|ExecutionTarget::Libvirt{gid,..}|ExecutionTarget::Firecracker{gid,..}|ExecutionTarget::Local{identity:SessionIdentity::Unix{gid,..}}=>*gid=n,ExecutionTarget::Local{..}|ExecutionTarget::Firemage|ExecutionTarget::Bwrap=>{}}}}}}
        }
    }
}

#[component]
pub(crate) fn NetworkFields(mut value: Signal<Profile>) -> Element {
    let network = match &value.read().runtime.network {
        NetworkAccess::Unrestricted => "unrestricted",
        NetworkAccess::Disabled => "disabled",
        NetworkAccess::Loopback => "loopback",
        NetworkAccess::Policy { .. } => "policy",
    };
    let execution = value.read().execution.clone();
    let is_network_restricted_unsupported = execution.is_guest_or_local_process()
        || matches!(execution, ExecutionTarget::Kubernetes { .. });
    let is_loopback_unsupported = matches!(
        execution,
        ExecutionTarget::Libvirt { .. } | ExecutionTarget::Firecracker { .. }
    );
    let incompatibility =
        network_incompatibility_message(&execution, &value.read().runtime.network);
    rsx! {
        fieldset{class:"full choice-list",legend{"Network access"}
            for (id,label,description) in [("unrestricted","Unrestricted","Allow outbound connections."),("disabled","Disabled","Block networking. Requires a Docker, Podman, Bubblewrap, libvirt VM, or Firecracker runtime."),("loopback","Loopback only","Allow connections within the runtime. Requires a Docker, Podman, or Bubblewrap runtime.")] {
                label{class:"check choice-row",input{r#type:"radio",name:"network-access",value:id,checked:network==id,disabled:(is_network_restricted_unsupported&&id!="unrestricted")||(is_loopback_unsupported&&id=="loopback"),onchange:move |_|value.write().runtime.network=match id{"disabled"=>NetworkAccess::Disabled,"loopback"=>NetworkAccess::Loopback,_=>NetworkAccess::Unrestricted}}span{"{label}" small{"{description}"}}}
            }
            if network=="policy"{p{role:"status","This profile uses an assigned network policy. Selecting another option replaces it."}}
            if let Some(message) = incompatibility {p{class:"error",role:"alert","{message}"}}
        }
    }
}

/// Validates profile execution and network settings before submission, returning the target tab and error message on failure.
pub(crate) fn ensure_runtime_settings(
    execution: &ExecutionTarget,
    network: &NetworkAccess,
) -> Result<(), (&'static str, &'static str)> {
    if matches!(
        execution,
        ExecutionTarget::Docker { image, .. }
            | ExecutionTarget::Podman { image, .. }
            | ExecutionTarget::Kubernetes { image, .. }
            if image.trim().is_empty()
    ) {
        return Err(("execution", "Enter a container image."));
    }
    if matches!(
        execution,
        ExecutionTarget::Kubernetes { uid, gid, .. } if *uid == 0 || *gid == 0
    ) {
        return Err((
            "execution",
            "Kubernetes pods require a non-root User ID and Group ID.",
        ));
    }
    if let Some(message) = network_incompatibility_message(execution, network) {
        return Err(("network", message));
    }
    Ok(())
}

/// Explain why a profile's execution target and network access cannot be combined.
pub(crate) fn network_incompatibility_message(
    execution: &ExecutionTarget,
    network: &NetworkAccess,
) -> Option<&'static str> {
    if execution.is_guest_or_local_process()
        && matches!(network, NetworkAccess::Disabled | NetworkAccess::Loopback)
    {
        return Some(
            "Local and Firemage targets cannot enforce disabled or loopback networking. Select a container, Bubblewrap, libvirt, or Firecracker target, or allow unrestricted networking.",
        );
    }
    if matches!(execution, ExecutionTarget::Kubernetes { .. })
        && matches!(network, NetworkAccess::Disabled | NetworkAccess::Loopback)
    {
        return Some(
            "Kubernetes pods do not support Disabled or Loopback networking. Select unrestricted networking, or choose a runtime that enforces it.",
        );
    }
    if matches!(execution, ExecutionTarget::Libvirt { .. })
        && matches!(network, NetworkAccess::Loopback)
    {
        return Some(
            "libvirt / QEMU VMs do not support loopback-only networking. Select unrestricted or disabled networking, or a container or Bubblewrap target.",
        );
    }
    if matches!(execution, ExecutionTarget::Firecracker { .. })
        && matches!(network, NetworkAccess::Loopback)
    {
        return Some(
            "Firecracker microVMs do not support loopback-only networking. Select disabled or unrestricted networking.",
        );
    }
    None
}
