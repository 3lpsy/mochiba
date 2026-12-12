/// Returns true when the given slug matches a documented runtime page.
pub fn is_known(id: &str) -> bool {
    matches!(
        id,
        "local"
            | "docker"
            | "podman"
            | "firemage"
            | "firecracker"
            | "libvirt"
            | "kubernetes"
            | "bwrap"
            | "in-process"
    )
}
