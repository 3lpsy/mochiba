/// Shared outline icon set for the Gatehouse web UI.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Brand,
    Sessions,
    Search,
    Compose,
    More,
    Settings,
    SignOut,
    Archive,
    Sliders,
    Back,
    Forward,
    Branch,
    Model,
    Chevron,
    Attach,
    Permissions,
    Effort,
    Terminal,
    Workspace,
    Context,
    Check,
    Copy,
    Switch,
    Stop,
    Info,
    File,
    Folder,
    Refresh,
    Split,
    Unified,
    Followup,
    Plus,
    Close,
    Upload,
    Edit,
    Send,
    Clock,
}

impl Glyph {
    /// Returns the SVG path data on a 24x24 viewBox.
    pub fn path(self) -> &'static str {
        match self {
            Self::Brand => "M3 18.5 7.5 5.5l4.5 10 4.5-10L21 18.5",
            Self::Sessions => "M3 4h18v16H3zM9 4v16",
            Self::Search => "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0m-2 5 6 6",
            Self::Compose => {
                "M12 4H5a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2v-7M11 13l1-4 7-7 3 3-7 7-4 1z"
            }
            Self::More => "M5 12h.1M12 12h.1M19 12h.1",
            Self::Settings => {
                "m10 3-.6 2.4-2 .9L5 5.7 3 9l1.8 1.7v2.6L3 15l2 3.3 2.4-.6 2 .9.6 2.4h4l.6-2.4 2-.9 2.4.6 2-3.3-1.8-1.7v-2.6L21 9l-2-3.3-2.4.6-2-.9L14 3zM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0"
            }
            Self::SignOut => "M10 4H4v16h6m-1-8h12m-5-5 5 5-5 5",
            Self::Archive => "M3 4h18v5H3zM5 9v11h14V9M9 13h6",
            Self::Sliders => "M3 7h5m4 0h9M3 17h10m4 0h4M8 4v6m8 4v6",
            Self::Branch => {
                "M6 8v8m2 0c0-5 9-2 9-8M8.5 5.5a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Zm0 13a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Zm11-13a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Z"
            }
            Self::Forward => "m9 5 7 7-7 7",
            Self::Back => "m14 5-7 7 7 7",
            Self::Model => {
                "M8 4v3m8-3v3M8 17v3m8-3v3M4 8h3m10 0h3M4 16h3m10 0h3M7 7h10v10H7zM10 10h4v4h-4z"
            }
            Self::Chevron => "m7 10 5 5 5-5",
            Self::Attach => "m8 13 6-6a3 3 0 0 1 4 4l-8 8a5 5 0 0 1-7-7l8-8m-5 11 8-8",
            Self::Permissions => "M12 3 4 6v5c0 5 8 10 8 10s8-5 8-10V6zM9 12l2 2 4-4",
            Self::Effort => "M4 17a9 9 0 1 1 16 0M12 13l4-6M8 18h8",
            Self::Terminal => "M3 4h18v16H3zM3 14h18M7 8l2 2-2 2m5 0h4",
            Self::Workspace => "M3 4h18v16H3zM15 4v16",
            Self::Context | Self::Folder => "M3 6h7l2 2h9v12H3z",
            Self::Switch => "M3 7h16m-4-4 4 4-4 4M21 17H5m4-4-4 4 4 4",
            Self::Stop => "M6 6h12v12H6z",
            Self::Info => "M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M12 11v6m0-10v.2",
            Self::Copy => "M8 8h12v13H8zM16 5V3H3v14h2",
            Self::Check => "m5 12 4 4L19 6",
            Self::File => "M5 3h9l5 5v13H5zM14 3v6h5M8 13h8m-8 4h5",
            Self::Refresh => "M19 4v5h-5m5 0a7.5 7.5 0 1 0 .5 5",
            Self::Split => "M3 4h18v16H3zM12 4v16",
            Self::Unified => "M3 4h18v16H3zM3 12h18",
            Self::Followup => "M12 6v6l4 2M21 12a9 9 0 1 1-2.6-6.4L21 8m0-4v4h-4",
            Self::Plus => "M12 5v14M5 12h14",
            Self::Close => "M6 6l12 12M18 6 6 18",
            Self::Upload => "M12 16V4m-5 5 5-5 5 5M4 17v2a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-2",
            Self::Edit => "M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5Z",
            Self::Send => "M12 19V5m-6 6 6-6 6 6",
            Self::Clock => "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18ZM12 7v5l3.5 2",
        }
    }

    pub fn stroke_width(self) -> &'static str {
        match self {
            Self::More => "3.2",
            Self::Brand => "2.2",
            _ => "1.75",
        }
    }
}
