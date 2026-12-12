use dioxus::prelude::*;

use crate::context::ApiContext;

/// Mounts the shared [`ApiContext`] above the auth shell and workbench.
#[component]
pub fn ApiProvider(children: Element) -> Element {
    use_context_provider(ApiContext::new);
    rsx! {
        {children}
    }
}

/// Reads the shared [`ApiContext`] from an ancestor [`ApiProvider`].
pub fn use_api() -> ApiContext {
    use_context::<ApiContext>()
}
