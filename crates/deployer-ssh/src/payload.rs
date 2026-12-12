use deployer::{Bootstrap, DeployError};
use tar::{Builder, EntryType, Header};
use zeroize::Zeroizing;

pub(crate) const MAX_PAYLOAD_BYTES: usize = 512 * 1024;
const MAX_ENDPOINT_BYTES: usize = 2_048;
const TAR_BLOCK_BYTES: usize = 512;
const TAR_EOF_BYTES: usize = 1_024;

/// Pack zero-secret enrollment files into an in-memory `0600` POSIX ustar tar archive.
pub(crate) fn pack_bootstrap_tar(bootstrap: &Bootstrap) -> Result<Zeroizing<Vec<u8>>, DeployError> {
    bootstrap.ensure_zero_secret()?;
    if !is_valid_https_endpoint(&bootstrap.endpoint) {
        return Err(DeployError::Invalid);
    }

    // Place token last and pre-allocate exact capacity inside Zeroizing so token bytes
    // are never copied across Vec reallocations or dropped unzeroized on error.
    let entries: [(&str, &[u8]); 4] = [
        ("ca.pem", bootstrap.server_ca.as_bytes()),
        ("worker.toml", bootstrap.orchestrator_config.as_bytes()),
        ("endpoint", bootstrap.endpoint.as_bytes()),
        ("token", bootstrap.token.as_bytes()),
    ];

    let exact_bytes = entries
        .iter()
        .try_fold(TAR_EOF_BYTES, |acc, (_, bytes)| {
            let padded = bytes
                .len()
                .div_ceil(TAR_BLOCK_BYTES)
                .checked_mul(TAR_BLOCK_BYTES)?;
            acc.checked_add(TAR_BLOCK_BYTES)?.checked_add(padded)
        })
        .ok_or(DeployError::Invalid)?;
    if exact_bytes > MAX_PAYLOAD_BYTES {
        return Err(DeployError::Invalid);
    }

    let mut archive = Zeroizing::new(Vec::with_capacity(exact_bytes));
    {
        let mut builder = Builder::new(&mut *archive);
        for (name, bytes) in entries {
            let mut header = Header::new_ustar();
            header.set_entry_type(EntryType::Regular);
            header.set_mode(0o600);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            builder
                .append_data(&mut header, name, bytes)
                .map_err(|_| DeployError::Invalid)?;
        }
        builder.finish().map_err(|_| DeployError::Invalid)?;
    }

    if archive.len() > MAX_PAYLOAD_BYTES {
        return Err(DeployError::Invalid);
    }
    Ok(archive)
}

fn is_valid_https_endpoint(endpoint: &str) -> bool {
    let Some(rest) = endpoint.strip_prefix("https://") else {
        return false;
    };
    if rest.is_empty()
        || endpoint.len() > MAX_ENDPOINT_BYTES
        || rest.starts_with('/')
        || rest.starts_with(':')
    {
        return false;
    }
    endpoint.bytes().all(|byte| {
        byte.is_ascii_graphic()
            && !matches!(
                byte,
                b'\''
                    | b'"'
                    | b'\\'
                    | b'`'
                    | b'$'
                    | b';'
                    | b'|'
                    | b'&'
                    | b'<'
                    | b'>'
                    | b'('
                    | b')'
                    | b'{'
                    | b'}'
                    | b'*'
                    | b'?'
                    | b'!'
                    | b'#'
                    | b'~'
                    | b'@'
            )
    })
}
