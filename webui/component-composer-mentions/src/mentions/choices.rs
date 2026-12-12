use gatehouse_webui_api::{Document, SessionSummary};
use gatehouse_webui_model::{Mention, MentionKind};
use gatehouse_wire::FilesystemEntry;

#[derive(Clone, PartialEq)]
pub(super) struct Choice {
    pub label: String,
    pub kind: &'static str,
    pub insert: String,
    pub is_directory: bool,
}
impl Choice {
    fn new(label: impl Into<String>, kind: &'static str, insert: String) -> Self {
        Self {
            label: label.into(),
            kind,
            insert,
            is_directory: false,
        }
    }
}
pub(super) fn directory(mention: &Mention) -> Option<&str> {
    if mention.kind != MentionKind::Reference
        || mention.query.starts_with("model:")
        || mention.query.starts_with("thread:")
    {
        return None;
    }
    let dir = mention.query.rsplit_once('/').map_or("", |(dir, _)| dir);
    if !dir.is_empty()
        && (dir.starts_with('/')
            || dir.contains('\\')
            || dir.split('/').any(|p| matches!(p, "" | ".." | ".")))
    {
        return None;
    }
    Some(dir)
}
#[derive(Clone, Copy)]
pub(super) struct Commands {
    pub has_stash: bool,
    pub has_session: bool,
}

pub(super) fn choices(
    mention: &Mention,
    files: &[FilesystemEntry],
    skills: &[String],
    models: &[String],
    threads: &[Document<SessionSummary>],
    commands: Commands,
    pulls: &[gatehouse_wire::PullRequest],
) -> Vec<Choice> {
    let query = mention.query.to_lowercase();
    let matches = |value: &str, query: &str| value.to_lowercase().contains(query);
    let mut rows = Vec::new();
    match mention.kind {
        MentionKind::Reference => {
            if let Some(dir) = directory(mention) {
                let needle = query.rsplit('/').next().unwrap_or("");
                for entry in files.iter().filter(|e| matches(&e.name, needle)).take(16) {
                    let path = if dir.is_empty() {
                        entry.name.clone()
                    } else {
                        format!("{dir}/{}", entry.name)
                    };
                    let mut choice = Choice::new(
                        &entry.name,
                        if entry.is_directory {
                            "Directory"
                        } else {
                            "File"
                        },
                        format!("@{}", path.replace(' ', "\\ ")),
                    );
                    if entry.is_directory {
                        choice.insert.push('/');
                        choice.label.push('/');
                        choice.is_directory = true;
                    }
                    rows.push(choice);
                }
            }
            for model in models
                .iter()
                .filter(|v| matches(v, query.strip_prefix("model:").unwrap_or(&query)))
                .take(4)
            {
                rows.push(Choice::new(model, "Model", format!("@model:{model}")));
            }
            for thread in threads
                .iter()
                .filter(|row| {
                    matches(
                        &row.value.title,
                        query.strip_prefix("thread:").unwrap_or(&query),
                    )
                })
                .take(4)
            {
                rows.push(Choice::new(
                    &thread.value.title,
                    "Thread",
                    format!("@thread:{}", thread.value.id),
                ));
            }
        }
        MentionKind::Skill => {
            for skill in skills.iter().filter(|s| matches(s, &query)).take(20) {
                rows.push(Choice::new(skill, "Skill", format!("${skill}")));
            }
        }
        MentionKind::Command => {
            // Keep "stash" before "stashes" so /sta always resolves /stash as #mention-0.
            for (command, label) in [
                ("stash", "Stash this draft"),
                ("stashes", "Manage saved stashes"),
                ("recall", "Recall stashed draft"),
                ("goal", "Set the session goal"),
            ] {
                if (command == "recall" && !commands.has_stash)
                    || (command == "goal" && !commands.has_session)
                {
                    continue;
                }
                if command.starts_with(&query) {
                    rows.push(Choice::new(format!("/{command}"), label, command.into()));
                }
            }
        }
        MentionKind::PullRequest => {
            for pr in pulls
                .iter()
                .filter(|pr| {
                    pr.number.to_string().starts_with(&query) || matches(&pr.title, &query)
                })
                .take(20)
            {
                rows.push(Choice::new(
                    format!("#{} {}", pr.number, pr.title),
                    "Pull request",
                    format!("#{}", pr.number),
                ));
            }
        }
    }
    rows
}
