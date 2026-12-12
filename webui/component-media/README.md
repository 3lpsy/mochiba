# mochiba-webui-component-media

Shared multimedia, document, and structured-data viewers for Mochiba conversation attachments and workspace file tabs.

- Classifies MIME types and file extensions into `MediaKind` aligned with `gatehouse_wire::AttachmentKind`.
- Provides `ImageViewer` (safe `<img src>` for raster and SVG with fullscreen lightbox), `PdfViewer` (inline verified PDF iframe), `AudioViewer`, `VideoViewer`, `HtmlViewer` (`sandbox=""` `srcdoc`), `JsonViewer` (bounded collapsible tree), `CsvViewer` (RFC-4180 CSV/TSV table), and `BinaryFileCard`.
