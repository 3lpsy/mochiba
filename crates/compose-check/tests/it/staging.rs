//! The dev Compose helper stages only source inputs into the image build context and refuses
//! images and package indexes outside the configured proxies.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

const COMPOSE: &str = "ci/internal/docker/compose";

struct Checkout {
    root: tempfile::TempDir,
    stub: tempfile::TempDir,
}

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn executable(path: &Path, contents: &str) {
    write(path, contents);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Checkout {
    // A checkout holding the real helper and its inputs, host secrets and outputs beside them.
    fn new() -> Self {
        let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = tempfile::tempdir().unwrap();
        for entry in std::fs::read_dir(repository.join(COMPOSE)).unwrap() {
            let entry = entry.unwrap();
            let target = root.path().join(COMPOSE).join(entry.file_name());
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(entry.path(), target).unwrap();
        }
        for (path, contents) in [
            (".env", "GATEHOUSE_DEV_PASSWORD=host-secret\n"),
            ("Cargo.toml", "[workspace]\n"),
            ("Cargo.lock", "version = 4\n"),
            ("rust-toolchain.toml", "[toolchain]\n"),
            ("crates/app/src/main.rs", "fn main() {}\n"),
            ("crates/app/auth.json", "host credential"),
            ("crates/app/.env.local", "host secret"),
            ("crates/app/server.key", "host key"),
            ("crates/app/README.md", "notes"),
            ("webui/app/index.html", "<html></html>"),
            ("webui/node_modules/package/index.js", "dependency"),
            ("target/debug/gatehouse", "host output"),
        ] {
            write(&root.path().join(path), contents);
        }
        let stub = tempfile::tempdir().unwrap();
        executable(
            &stub.path().join("podman"),
            "#!/bin/sh\nfor argument; do [ \"$argument\" = build ] && exec cp -R \"$COMPOSE_BUILD_CONTEXT\" \"$STAGED\"; done\nexit 0\n",
        );
        executable(
            &stub.path().join("git"),
            "#!/bin/sh\necho 0123456789abcdef0123456789abcdef01234567\n",
        );
        Self { root, stub }
    }

    fn build(&self, overrides: &[(&str, &str)]) -> Output {
        let mut command = std::process::Command::new("bash");
        command
            .arg(self.root.path().join(COMPOSE).join("dev.sh"))
            .arg("build")
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.stub.path().display()),
            )
            .env("HOME", self.root.path())
            .env("TMPDIR", self.root.path())
            .env("STAGED", self.staged())
            .env("COMPOSE_ENGINE", "podman")
            .env(
                "COMPOSE_BASE_IMAGE",
                "images.example/library/node:22-trixie",
            )
            .env(
                "COMPOSE_RUST_IMAGE",
                "images.example/forge-ci/rust-browser:v0.7.4",
            )
            .env(
                "COMPOSE_CARGO_REGISTRY",
                "sparse+https://packages.example/cargo/",
            )
            .env("COMPOSE_NPM_REGISTRY", "https://packages.example/npm/");
        for (name, value) in overrides {
            command.env(name, value);
        }
        command.output().unwrap()
    }

    fn staged(&self) -> PathBuf {
        self.stub.path().join("staged")
    }
}

#[test]
fn build_context_holds_sources_but_never_host_secrets_or_outputs() {
    let checkout = Checkout::new();
    let output = checkout.build(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let staged = checkout.staged();
    for present in [
        "crates/app/src/main.rs",
        "webui/app/index.html",
        "Cargo.lock",
        "Dockerfile",
        ".dockerignore",
    ] {
        assert!(staged.join(present).is_file(), "{present} missing");
    }
    for absent in [
        ".env",
        "crates/app/auth.json",
        "crates/app/.env.local",
        "crates/app/server.key",
        "crates/app/README.md",
        "webui/node_modules",
        "target",
    ] {
        assert!(!staged.join(absent).exists(), "{absent} staged");
    }
    let ignore = std::fs::read_to_string(staged.join(".dockerignore")).unwrap();
    assert!(ignore.lines().any(|line| line == "**/.env"));
}

#[test]
fn public_registries_and_credentials_in_proxy_urls_are_refused_before_any_build() {
    let checkout = Checkout::new();
    for refused in [
        ("COMPOSE_BASE_IMAGE", "docker.io/library/node:22"),
        ("COMPOSE_RUST_IMAGE", "images.example/rust@sha256:abc"),
        (
            "COMPOSE_NPM_REGISTRY",
            "https://user:password@packages.example/npm/",
        ),
        ("COMPOSE_NPM_REGISTRY", "https://registry.npmjs.org/"),
        ("COMPOSE_CARGO_REGISTRY", "sparse+https://index.crates.io/"),
        (
            "COMPOSE_CARGO_REGISTRY",
            "sparse+http://packages.example/cargo/",
        ),
    ] {
        let output = checkout.build(&[refused]);
        assert!(!output.status.success(), "{refused:?} accepted");
        assert!(
            !checkout.staged().exists(),
            "{refused:?} reached the engine"
        );
    }
}
