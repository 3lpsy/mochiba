#[derive(Clone, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub style: String,
}
pub fn render(screen: &vt100::Screen) -> Vec<Vec<Span>> {
    let (rows, columns) = screen.size();
    (0..rows)
        .map(|row| {
            let mut spans = Vec::<Span>::new();
            for column in 0..columns {
                let Some(cell) = screen.cell(row, column) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let cursor = !screen.hide_cursor() && screen.cursor_position() == (row, column);
                let mut fg = color(cell.fgcolor(), "#eee");
                let mut bg = color(cell.bgcolor(), "transparent");
                if cell.inverse() ^ cursor {
                    std::mem::swap(&mut fg, &mut bg);
                    if fg == "transparent" {
                        fg = "#000".into();
                    }
                }
                let style = format!(
                    "color:{fg};background:{bg};font-weight:{};font-style:{};text-decoration:{}",
                    if cell.bold() { "bold" } else { "normal" },
                    if cell.italic() { "italic" } else { "normal" },
                    if cell.underline() {
                        "underline"
                    } else {
                        "none"
                    }
                );
                let text = if cell.contents().is_empty() {
                    " "
                } else {
                    cell.contents()
                };
                if let Some(span) = spans.last_mut().filter(|span| span.style == style) {
                    span.text.push_str(text);
                } else {
                    spans.push(Span {
                        text: text.into(),
                        style,
                    });
                }
            }
            spans
        })
        .collect()
}
fn color(value: vt100::Color, fallback: &str) -> String {
    match value {
        vt100::Color::Default => fallback.into(),
        vt100::Color::Rgb(r, g, b) => format!("rgb({r},{g},{b})"),
        vt100::Color::Idx(index) => {
            const PALETTE: [&str; 16] = [
                "#111", "#cf6666", "#8bbf75", "#d3bd75", "#7e9fd4", "#b795d1", "#78bcb7", "#ccc",
                "#777", "#ff9696", "#b4e49d", "#ffe3a0", "#a6c8ff", "#d5baff", "#a4e7e1", "#fff",
            ];
            if index < 16 {
                PALETTE[index as usize].into()
            } else if index >= 232 {
                let gray = 8 + (index - 232) * 10;
                format!("rgb({gray},{gray},{gray})")
            } else {
                let index = index - 16;
                let component = |n| if n == 0 { 0 } else { 55 + n * 40 };
                format!(
                    "rgb({},{},{})",
                    component(index / 36),
                    component(index / 6 % 6),
                    component(index % 6)
                )
            }
        }
    }
}
