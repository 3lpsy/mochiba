# mochiba-webui-component-attachments

Composer attachment intake, browser handle side-map, immediate XHR upload manager, and preview strip.

- Isolates non-`Eq` browser `Blob`/`File`, `blob:` object URLs, and XHR abort handles in `AttachmentHandles`, keeping `gatehouse_webui_model::DraftAttachment` pure-Rust.
- Streams up to 100 attachments (10 MiB images, 50 MiB general files) directly from DOM `File` handles with 3x bounded parallel XHR concurrency, byte-level progress, retry, and server cleanup.
- Auto-converts plain-text clipboard pastes over 32 KiB (up to 50 MiB) into named uploaded attachments.
