use crate::publish_model::{
    PUBLISH_KINDS, default_api_base, is_git_credential, is_safe_http_url, kind_id, parse_kind,
};
use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client};
use gatehouse_wire::{
    ForgeKind, PublishRepositoryRequest, PublishRepositoryResponse, RequestId, SessionId,
};

#[component]
pub(crate) fn PublishForm(
    client: Client,
    session: SessionId,
    head: String,
    initial_branch: String,
    onpublished: EventHandler<PublishRepositoryResponse>,
) -> Element {
    let mut kind = use_signal(|| ForgeKind::Github);
    let mut api_base = use_signal(|| default_api_base(ForgeKind::Github).to_owned());
    let mut repository = use_signal(String::new);
    let mut owner = use_signal(String::new);
    let mut name = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut private = use_signal(|| true);
    let mut branch = use_signal(move || {
        if initial_branch.is_empty() {
            "main".to_owned()
        } else {
            initial_branch
        }
    });
    let mut api_cred = use_signal(String::new);
    let mut push_cred = use_signal(String::new);
    let mut push_username = use_signal(String::new);
    let mut create_connection = use_signal(|| true);
    let mut request_id = use_signal(RequestId::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut published = use_signal(|| None::<PublishRepositoryResponse>);

    let api_creds = client.clone();
    let credentials = use_resource(move || {
        let api = api_creds.clone();
        async move { api.credentials().await }
    });
    let git_creds: Vec<_> = credentials
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .map(|items| {
            items
                .iter()
                .filter(|c| is_git_credential(c))
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let submit_client = client.clone();
    let head_oid = head.clone();
    let on_submit = move |event: FormEvent| {
        event.prevent_default();
        if busy() {
            return;
        }
        error.set(String::new());
        let current_kind = kind();
        let opt = |s: String| {
            let trimmed = s.trim().to_owned();
            (!trimmed.is_empty()).then_some(trimmed)
        };
        let req = PublishRepositoryRequest {
            request_id: request_id(),
            kind: current_kind,
            api_base: (current_kind != ForgeKind::Git)
                .then(|| opt(api_base()))
                .flatten(),
            repository: (current_kind == ForgeKind::Git)
                .then(|| opt(repository()))
                .flatten(),
            owner: (current_kind != ForgeKind::Git)
                .then(|| opt(owner()))
                .flatten(),
            name: (current_kind != ForgeKind::Git)
                .then(|| opt(name()))
                .flatten(),
            description: opt(description()),
            private: private(),
            branch: branch().trim().to_owned(),
            head: head_oid.clone(),
            api_credential_id: (current_kind != ForgeKind::Git)
                .then(|| opt(api_cred()))
                .flatten(),
            push_credential_id: opt(push_cred()),
            push_username: opt(push_username()),
            create_connection: create_connection(),
        };
        if req.branch.is_empty() {
            error.set("Enter a branch name to push.".into());
            return;
        }
        if current_kind == ForgeKind::Git {
            if req.repository.is_none() {
                error.set("Enter an existing HTTPS repository URL.".into());
                return;
            }
            if req.push_credential_id.is_none() {
                error.set("Choose a Vault push credential.".into());
                return;
            }
        } else if req.api_base.is_none() || req.name.is_none() || req.api_credential_id.is_none() {
            error.set("Enter API base URL, repository name, and API credential.".into());
            return;
        }
        let api = submit_client.clone();
        busy.set(true);
        spawn(async move {
            match api.publish_repository(session, &req).await {
                Ok(resp) => {
                    request_id.set(RequestId::new());
                    published.set(Some(resp.clone()));
                    onpublished.call(resp);
                }
                Err(failure) => {
                    // Rotate idempotency key on non-transient failures so corrected retries do not hit 409.
                    if failure != ApiError::Unavailable {
                        request_id.set(RequestId::new());
                    }
                    error.set(failure.to_string());
                }
            }
            busy.set(false);
        });
    };

    rsx! {
        form { class: "git-publish-form", onsubmit: on_submit,
            label { "Host kind"
                select {
                    value: kind_id(kind()),
                    onchange: move |e| {
                        let next = parse_kind(&e.value());
                        kind.set(next);
                        api_base.set(default_api_base(next).to_owned());
                        request_id.set(RequestId::new());
                    },
                    for (k, label) in PUBLISH_KINDS {
                        option { value: kind_id(k), "{label}" }
                    }
                }
            }
            if kind() == ForgeKind::Git {
                label { "Repository HTTPS URL"
                    input { required: true, placeholder: "https://git.example.com/team/repo.git", value: repository(), oninput: move |e| { repository.set(e.value()); request_id.set(RequestId::new()); } }
                }
            } else {
                label { "Forge API base URL"
                    input { required: true, placeholder: "https://api.github.com", value: api_base(), oninput: move |e| { api_base.set(e.value()); request_id.set(RequestId::new()); } }
                }
                label { "Owner / organization (optional)"
                    input { maxlength: 100, placeholder: "Leave blank for personal account", value: owner(), oninput: move |e| { owner.set(e.value()); request_id.set(RequestId::new()); } }
                }
                label { "Repository name"
                    input { required: true, maxlength: 100, placeholder: "my-project", value: name(), oninput: move |e| { name.set(e.value()); request_id.set(RequestId::new()); } }
                }
                label { "Description (optional)"
                    input { maxlength: 256, value: description(), oninput: move |e| { description.set(e.value()); request_id.set(RequestId::new()); } }
                }
                label { class: "check",
                    input { r#type: "checkbox", checked: private(), onchange: move |e| { private.set(e.checked()); request_id.set(RequestId::new()); } }
                    "Private repository"
                }
                label { "API Vault credential"
                    select { required: true, value: api_cred(), onchange: move |e| { api_cred.set(e.value()); request_id.set(RequestId::new()); },
                        option { value: "", "Choose a Git hosting secret" }
                        for cred in &git_creds {
                            option { key: "api-{cred.metadata.id}", value: "{cred.metadata.id}", "{cred.metadata.label}" }
                        }
                    }
                }
            }
            label { if kind() == ForgeKind::Git { "Push Vault credential" } else { "Push Vault credential (optional)" }
                select { required: kind() == ForgeKind::Git, value: push_cred(), onchange: move |e| { push_cred.set(e.value()); request_id.set(RequestId::new()); },
                    option { value: "", if kind() == ForgeKind::Git { "Choose a Git secret" } else { "Reuse API credential" } }
                    for cred in &git_creds {
                        option { key: "push-{cred.metadata.id}", value: "{cred.metadata.id}", "{cred.metadata.label}" }
                    }
                }
            }
            label { "Branch"
                input { required: true, value: branch(), oninput: move |e| { branch.set(e.value()); request_id.set(RequestId::new()); } }
            }
            label { "Push username (optional)"
                input { maxlength: 256, placeholder: "git", value: push_username(), oninput: move |e| { push_username.set(e.value()); request_id.set(RequestId::new()); } }
            }
            label { class: "check",
                input { r#type: "checkbox", checked: create_connection(), onchange: move |e| { create_connection.set(e.checked()); request_id.set(RequestId::new()); } }
                "Create Git connection for PR and push actions"
            }
            small { "HEAD {head:.8}" }
            if !error().is_empty() {
                p { role: "alert", "{error}" }
            }
            if let Some(resp) = published() {
                p { role: "status",
                    "Published to "
                    if let Some(url) = resp.web_url {
                        if is_safe_http_url(&url) {
                            a { href: "{url}", target: "_blank", rel: "noopener noreferrer", "{url}" }
                        } else {
                            "{url}"
                        }
                    } else {
                        "{resp.repository}"
                    }
                }
            }
            button { r#type: "submit", class: "primary", disabled: busy(), "Publish repository" }
        }
    }
}
