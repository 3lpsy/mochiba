use dioxus::prelude::*;
use gatehouse_workspace::{LargeFileBehavior, Workspace};
#[component]
pub(super) fn TransferFields(mut value: Signal<Workspace>) -> Element {
    let current = value();
    rsx! {details{class:"full workspace-section",summary{"File transfer"}
    p{class:"field-help","Saved for future workspace transfers. Transfers between orchestrators are not connected yet."}
    label{class:"check",input{r#type:"checkbox",checked:current.transfer.honor_gitignore,onchange:move |event|value.write().transfer.honor_gitignore=event.checked()},"Respect .gitignore"}
    label{"Additional excludes" textarea{rows:4,value:current.transfer.excludes.join("\n"),oninput:move |event|value.write().transfer.excludes=event.value().lines().map(str::trim).filter(|v|!v.is_empty()).map(str::to_owned).collect()}small{"One relative pattern per line."}}
    div{class:"fields-grid",
    label{"Maximum file size (MiB)" input{r#type:"number",min:1,max:1_048_576,step:1,value:current.transfer.max_file_bytes/1_048_576,oninput:move |event|value.write().transfer.max_file_bytes=event.value().parse::<u64>().unwrap_or(0).saturating_mul(1_048_576)}}
    label{"Maximum snapshot size (MiB)" input{r#type:"number",min:1,max:1_048_576,step:1,value:current.transfer.max_snapshot_bytes/1_048_576,oninput:move |event|value.write().transfer.max_snapshot_bytes=event.value().parse::<u64>().unwrap_or(0).saturating_mul(1_048_576)}}
    }
    label{"Oversized files" select{value:if current.transfer.large_files==LargeFileBehavior::Reject{"reject"}else{"exclude"},onchange:move |event|value.write().transfer.large_files=if event.value()=="reject"{LargeFileBehavior::Reject}else{LargeFileBehavior::ExcludeWithReport},option{value:"reject",selected:current.transfer.large_files==LargeFileBehavior::Reject,"Stop and explain"}option{value:"exclude",selected:current.transfer.large_files==LargeFileBehavior::ExcludeWithReport,"Skip and report"}}}
    }}
}
