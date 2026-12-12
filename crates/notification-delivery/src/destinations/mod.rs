mod service;
mod store;
mod test_send;
mod validate;

pub use service::{NotificationDestinations, ensure_full_account_scope};
pub(crate) use store::{StoredNotificationDestination, get_usable_dynamic_destination};
