use serde::{Deserialize, Serialize};

pub const LEFT_MIN: f64 = 234.0;
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    Left,
    Right,
    Terminal,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelSizes {
    pub left: f64,
    pub right: f64,
    pub terminal: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
}
impl PanelSizes {
    pub fn defaults(viewport: Viewport) -> Self {
        Self {
            left: LEFT_MIN,
            right: (viewport.width - LEFT_MIN) * 0.48,
            terminal: 260.0,
        }
        .clamped(viewport)
    }
    pub fn value(self, axis: Axis) -> f64 {
        match axis {
            Axis::Left => self.left,
            Axis::Right => self.right,
            Axis::Terminal => self.terminal,
        }
    }
    pub fn set(&mut self, axis: Axis, value: f64, viewport: Viewport) {
        let (minimum, maximum) = limits(axis, viewport);
        let value = if value.is_finite() {
            value.clamp(minimum, maximum)
        } else {
            minimum
        };
        match axis {
            Axis::Left => self.left = value,
            Axis::Right => self.right = value,
            Axis::Terminal => self.terminal = value,
        }
    }
    #[must_use]
    pub fn clamped(mut self, viewport: Viewport) -> Self {
        if viewport.width > 760.0 {
            self.set(Axis::Left, self.left, viewport);
            self.set(Axis::Right, self.right, viewport);
        }
        self.set(Axis::Terminal, self.terminal, viewport);
        self
    }
    pub fn style(self) -> String {
        format!(
            "--sessions-width:{}px;--workspace-panel-width:{}px;--terminal-height:{}px",
            self.left, self.right, self.terminal
        )
    }
}
pub(crate) fn limits(axis: Axis, viewport: Viewport) -> (f64, f64) {
    match axis {
        Axis::Left => {
            let max = (viewport.width * 0.33).max(0.0);
            (LEFT_MIN.min(max), max)
        }
        Axis::Right => {
            let max = (viewport.width * 0.33).max(0.0);
            (
                ((viewport.width - LEFT_MIN) * 0.24).max(120.0).min(max),
                max,
            )
        }
        Axis::Terminal => {
            let max = (viewport.height * 0.5).max(0.0);
            (160.0_f64.min(max), max)
        }
    }
}
