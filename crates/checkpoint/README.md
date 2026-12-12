# mochiba-checkpoint

Validates and encodes portable workspace files exchanged by the gateway and its workers. The archive carries relative paths, regular files, executable flags and empty directories. Decoding bounds compressed data, expanded data, file count and path depth before restoration.

Archives hold up to 4 MiB of gzip data and 32 MiB of file contents. `ArchiveParts` checks ordered 256 KiB encoded chunks against the byte count and SHA-256 digest in the manifest before returning a workspace.
