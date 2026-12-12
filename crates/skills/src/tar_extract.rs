use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::Read,
    path::{Component, Path, PathBuf},
};

use gatehouse_wire::{MAX_ASSET_BYTES, MAX_ASSET_COLLECTION_BYTES};
use mochiba_state::ServerError;

use crate::{fetch::FetchFailure, validation::ensure_skill_content};

const EXPANDED_LIMIT: u64 = 64 * 1024 * 1024;
const MAX_TAR_ENTRIES: usize = 20_000;
const MAX_EXTRACTED_FILES: usize = 128;

#[derive(Debug, Clone)]
pub(crate) struct ExtractOptions {
    pub strip_top_dir: bool,
    pub require_skill_md: bool,
    pub single_file_key: String,
}

pub(crate) fn extract_gzip(
    bytes: &[u8],
    selected: &str,
    options: &ExtractOptions,
) -> Result<BTreeMap<String, Vec<u8>>, FetchFailure> {
    let decoder = flate2::read::GzDecoder::new(bytes).take(EXPANDED_LIMIT);
    extract_tar_reader(decoder, selected, options)
}

pub(crate) fn extract_tar(
    bytes: &[u8],
    selected: &str,
    options: &ExtractOptions,
) -> Result<BTreeMap<String, Vec<u8>>, FetchFailure> {
    let reader = std::io::Cursor::new(bytes).take(EXPANDED_LIMIT);
    extract_tar_reader(reader, selected, options)
}

fn extract_tar_reader<R: Read>(
    reader: std::io::Take<R>,
    selected: &str,
    options: &ExtractOptions,
) -> Result<BTreeMap<String, Vec<u8>>, FetchFailure> {
    let mut archive = tar::Archive::new(reader);
    let selected = selected.trim_matches('/');
    let mut files = BTreeMap::new();
    let mut total = 0_usize;
    let mut entries = 0_usize;

    for entry in archive.entries().map_err(|_| invalid_archive())? {
        entries += 1;
        if entries > MAX_TAR_ENTRIES {
            return Err(invalid_archive());
        }
        let mut entry = entry.map_err(|_| invalid_archive())?;
        let raw_path = entry.path().map_err(|_| invalid_archive())?.into_owned();
        if raw_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(invalid_archive());
        }
        // Skip validated directory entries before subpath matching so parent/selected dirs pass.
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let relative: PathBuf = if options.strip_top_dir {
            raw_path.components().skip(1).collect()
        } else {
            raw_path
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        let Some(mapped_name) = match_selected(&relative, selected, options)? else {
            continue;
        };
        if !entry.header().entry_type().is_file() {
            return Err(invalid_archive());
        }
        if mapped_name.is_empty()
            || mapped_name.contains('\\')
            || mapped_name.len() > 2048
            || entry.size() > MAX_ASSET_BYTES as u64
            || files.len() >= MAX_EXTRACTED_FILES
        {
            return Err(invalid_archive());
        }
        let mut content = Vec::new();
        entry
            .read_to_end(&mut content)
            .map_err(|_| invalid_archive())?;
        if content.len() > MAX_ASSET_BYTES {
            return Err(invalid_archive());
        }
        total = total
            .checked_add(content.len())
            .ok_or_else(invalid_archive)?;
        if total > MAX_ASSET_COLLECTION_BYTES || files.insert(mapped_name, content).is_some() {
            return Err(invalid_archive());
        }
    }
    if archive.into_inner().limit() == 0 || files.is_empty() {
        return Err(invalid_archive());
    }
    if options.require_skill_md {
        let skill_md = files.get("SKILL.md").ok_or_else(invalid_archive)?;
        let text = std::str::from_utf8(skill_md).map_err(|_| invalid_archive())?;
        ensure_skill_content(text).map_err(|_| invalid_archive())?;
    }
    Ok(files)
}

fn match_selected(
    relative: &Path,
    selected: &str,
    options: &ExtractOptions,
) -> Result<Option<String>, FetchFailure> {
    if selected.is_empty() {
        return relative
            .to_str()
            .map(|value| Some(value.to_owned()))
            .ok_or_else(invalid_archive);
    }
    let selected_path = Path::new(selected);
    if relative == selected_path {
        if options.require_skill_md {
            if relative.file_name() != Some(OsStr::new("SKILL.md")) {
                return Err(invalid_archive());
            }
            return Ok(Some("SKILL.md".into()));
        }
        return Ok(Some(options.single_file_key.clone()));
    }
    let Ok(stripped) = relative.strip_prefix(selected_path) else {
        return Ok(None);
    };
    if stripped.as_os_str().is_empty() {
        return Ok(None);
    }
    stripped
        .to_str()
        .map(|value| Some(value.to_owned()))
        .ok_or_else(invalid_archive)
}

const fn invalid_archive() -> FetchFailure {
    FetchFailure::new(
        ServerError::Invalid,
        "invalid_archive",
        "Remote archive is invalid or exceeds safety limits",
    )
}
