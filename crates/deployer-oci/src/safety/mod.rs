mod budget;
mod fs_ops;
mod paths;

pub(crate) use budget::open_regular_nofollow;
pub use budget::{DEFAULT_MAX_ENTRIES, ExtractionBudget, is_valid_sha256_hex};
pub(crate) use fs_ops::{
    WhiteoutAction, apply_opaque_dir, apply_whiteout_entry, classify_whiteout, remove_path_nofollow,
};
pub use fs_ops::{remove_dir_all_nofollow, restore_dir_write_bits};
pub use paths::{ensure_no_symlink_ancestors, ensure_symlink_contained, sanitize_relative_path};
