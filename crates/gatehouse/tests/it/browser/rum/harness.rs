use super::super::{fixture, model::Result};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub const FILE: &str = "webui/app/examples/rum_error_bridge.rs";
const SOURCE: &str = include_str!("../../../../../../webui/app/examples/rum_error_bridge.rs");
pub fn line() -> Result<u64> {
    let lines = SOURCE
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            line.trim_start()
                .starts_with("gatehouse_webui_logging::error!(")
        })
        .map(|(index, _)| index + 1)
        .collect::<Vec<_>>();
    match lines.as_slice() {
        [line] => Ok(u64::try_from(*line)?),
        _ => Err("one real Rust ERROR callsite required".into()),
    }
}
pub fn assets() -> Result<BTreeMap<String, Vec<u8>>> {
    let root = std::env::var_os("MOCHIBA_RUM_BRIDGE_DIR")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || fixture::repository().join("webui/dist/rum-harness"),
            PathBuf::from,
        );
    if fs::symlink_metadata(&root)?.file_type().is_symlink() {
        return Err("owned native harness directory required".into());
    }
    let mut result = BTreeMap::new();
    let mut total = 0usize;
    load(&root, &root, 0, &mut total, &mut result)?;
    if !["index.html", "bootstrap.js", "bridge.js", "bridge_bg.wasm"]
        .iter()
        .all(|name| result.contains_key(*name))
        || !result["bridge_bg.wasm"].starts_with(b"\0asm\x01\0\0\0")
    {
        return Err("complete real WASM harness assets required".into());
    }
    Ok(result)
}
fn load(
    root: &Path,
    directory: &Path,
    depth: usize,
    total: &mut usize,
    result: &mut BTreeMap<String, Vec<u8>>,
) -> Result {
    if depth > 8 {
        return Err("harness directory depth exceeds bound".into());
    }
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let info = fs::symlink_metadata(&path)?;
        if info.is_dir() {
            load(root, &path, depth + 1, total, result)?;
            continue;
        }
        let name = path
            .strip_prefix(root)?
            .to_str()
            .ok_or("UTF-8 harness filename required")?;
        if !info.is_file()
            || info.nlink() != 1
            || name.len() > 256
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
            || !matches!(
                path.extension().and_then(|v| v.to_str()),
                Some("js" | "wasm" | "html")
            )
            || result.len() == 64
            || info.len() == 0
            || info.len() > 16 * 1024 * 1024
        {
            return Err("bounded regular harness asset required".into());
        }
        let size = usize::try_from(info.len())?;
        if *total + size > 16 * 1024 * 1024 {
            return Err("harness assets exceed total bound".into());
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        let held = file.metadata()?;
        if held.dev() != info.dev()
            || held.ino() != info.ino()
            || held.len() != info.len()
            || held.nlink() != 1
        {
            return Err("harness asset changed before read".into());
        }
        let mut bytes = Vec::new();
        file.by_ref()
            .take(u64::try_from(size)? + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() != size {
            return Err("harness asset changed while reading".into());
        }
        *total += size;
        result.insert(name.to_owned(), bytes);
    }
    Ok(())
}
