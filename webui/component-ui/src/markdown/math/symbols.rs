//! LaTeX math symbol lookup table and XML escaping helper.

pub(super) fn symbol_for_command(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "alpha" => "<mi>\u{03b1}</mi>",
        "beta" => "<mi>\u{03b2}</mi>",
        "gamma" => "<mi>\u{03b3}</mi>",
        "delta" => "<mi>\u{03b4}</mi>",
        "epsilon" | "varepsilon" => "<mi>\u{03b5}</mi>",
        "theta" => "<mi>\u{03b8}</mi>",
        "lambda" => "<mi>\u{03bb}</mi>",
        "mu" => "<mi>\u{03bc}</mi>",
        "pi" => "<mi>\u{03c0}</mi>",
        "rho" => "<mi>\u{03c1}</mi>",
        "sigma" => "<mi>\u{03c3}</mi>",
        "tau" => "<mi>\u{03c4}</mi>",
        "phi" | "varphi" => "<mi>\u{03c6}</mi>",
        "omega" => "<mi>\u{03c9}</mi>",
        "Gamma" => "<mi>\u{0393}</mi>",
        "Delta" => "<mi>\u{0394}</mi>",
        "Theta" => "<mi>\u{0398}</mi>",
        "Lambda" => "<mi>\u{039b}</mi>",
        "Pi" => "<mi>\u{03a0}</mi>",
        "Sigma" => "<mi>\u{03a3}</mi>",
        "Phi" => "<mi>\u{03a6}</mi>",
        "Omega" => "<mi>\u{03a9}</mi>",
        "sum" => "<mo>\u{2211}</mo>",
        "prod" => "<mo>\u{220f}</mo>",
        "int" => "<mo>\u{222b}</mo>",
        "infty" => "<mi>\u{221e}</mi>",
        "pm" => "<mo>\u{00b1}</mo>",
        "mp" => "<mo>\u{2213}</mo>",
        "times" => "<mo>\u{00d7}</mo>",
        "cdot" => "<mo>\u{22c5}</mo>",
        "div" => "<mo>\u{00f7}</mo>",
        "le" | "leq" => "<mo>\u{2264}</mo>",
        "ge" | "geq" => "<mo>\u{2265}</mo>",
        "ne" | "neq" => "<mo>\u{2260}</mo>",
        "approx" => "<mo>\u{2248}</mo>",
        "equiv" => "<mo>\u{2261}</mo>",
        "to" | "rightarrow" => "<mo>\u{2192}</mo>",
        "leftarrow" => "<mo>\u{2190}</mo>",
        "Rightarrow" => "<mo>\u{21d2}</mo>",
        "in" => "<mo>\u{2208}</mo>",
        "notin" => "<mo>\u{2209}</mo>",
        "subset" => "<mo>\u{2282}</mo>",
        "cup" => "<mo>\u{222a}</mo>",
        "cap" => "<mo>\u{2229}</mo>",
        "forall" => "<mo>\u{2200}</mo>",
        "exists" => "<mo>\u{2203}</mo>",
        "nabla" => "<mo>\u{2207}</mo>",
        "partial" => "<mo>\u{2202}</mo>",
        "dots" | "ldots" => "<mo>\u{2026}</mo>",
        _ => return None,
    })
}

pub(super) fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}
