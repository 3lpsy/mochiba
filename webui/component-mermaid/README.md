# mochiba-webui-component-mermaid

Pure-Rust offline Mermaid diagram parser, layout engine, and dark-mode SVG renderer for the Mochiba WebUI.

- Supports flowchart, sequence, state, class, ER, mindmap, and pie diagrams with zero external JS or CDN dependencies.
- Enforces source size, node count, and edge count bounds and XML-escapes every label without `<script>`, `foreignObject`, or event handlers.
- Provides the interactive `MermaidBlock` component with Diagram/Source toggle, zoom/pan, fullscreen expand modal, copy source, and `.svg` download.
