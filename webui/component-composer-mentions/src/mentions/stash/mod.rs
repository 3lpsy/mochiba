mod drawer;
mod store;

#[cfg(test)]
mod tests;

pub use drawer::StashDrawer;
pub use store::{
    Stash, StashEntry, merge_recalled_attachments, merge_recalled_text,
    ready_attachments_for_stash, recall_notice,
};
