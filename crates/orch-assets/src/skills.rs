use gatehouse_wire::{AssetPlacement, HarnessKind, ResolvedAsset};

/// Resolve managed skill paths only after the session selects its harness.
pub fn resolve_harness_skills(
    harness: HarnessKind,
    assets: &[ResolvedAsset],
) -> Vec<ResolvedAsset> {
    let prefix = match harness {
        HarnessKind::Antigravity => ".gemini/config/skills",
        HarnessKind::Claude => ".claude/skills",
        HarnessKind::Acp | HarnessKind::Codex => ".agents/skills",
        HarnessKind::OpenCode => ".config/opencode/skills",
    };
    assets
        .iter()
        .cloned()
        .map(|mut asset| {
            if asset.placement == AssetPlacement::Harness {
                asset.placement = AssetPlacement::Home;
                asset.target = format!("{prefix}/{}", asset.target);
            }
            asset
        })
        .collect()
}
