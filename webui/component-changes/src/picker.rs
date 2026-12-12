use crate::presentation;
use dioxus::prelude::*;
use gatehouse_wire::ChangedFile;

pub(crate) fn selected_file<'a>(
    files: &'a [ChangedFile],
    selection: Option<&(String, bool)>,
) -> Option<(&'a ChangedFile, bool)> {
    if let Some((path, stage)) = selection
        && let Some(file) = files.iter().find(|file| &file.path == path)
    {
        return [*stage, !*stage]
            .into_iter()
            .find(|staged| presentation::is_in_group(file, *staged))
            .map(|staged| (file, staged));
    }
    [false, true].into_iter().find_map(|staged| {
        files
            .iter()
            .find(|file| presentation::is_in_group(file, staged))
            .map(|file| (file, staged))
    })
}

#[component]
pub(crate) fn FileList(
    files: Vec<ChangedFile>,
    active: Option<(String, bool)>,
    onselect: EventHandler<(String, bool)>,
) -> Element {
    rsx! {
        for (staged, label) in [(true,"Staged"),(false,"Working tree")] {
            if files.iter().any(|file| presentation::is_in_group(file, staged)) {
                h3 { "{label}" }
                ul { class:"changed-files",
                    for file in files.iter().filter(|file| presentation::is_in_group(file, staged)) {
                        li { key:"{file.path}",
                            button {
                                class:"change-row", aria_label:"Review {file.path} ({label})", aria_pressed:active.as_ref().is_some_and(|(path,stage)| path == &file.path && *stage == staged),
                                onclick:{ let path = file.path.clone(); move |_| onselect.call((path.clone(), staged)) },
                                span {class:"change-path", "{file.path}"}
                                if let Some(previous) = &file.previous_path { small {"from {previous}"} }
                                span {class:"change-status","{presentation::status_label(file, staged)}"}
                            }
                        }
                    }
                }
            }
        }
    }
}
