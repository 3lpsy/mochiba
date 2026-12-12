use super::tokens_for_language;

fn has_token(tokens: &[(&str, String)], class: &str, needle: &str) -> bool {
    tokens
        .iter()
        .any(|(c, t)| *c == class && t.contains(needle))
}

#[test]
fn highlights_rust_ts_python_go_shell_sql_and_cpp() {
    let rust = tokens_for_language(
        "rust",
        "#[derive(Debug)] pub fn f<'a>() { println!(\"hi\"); }",
    );
    assert!(has_token(&rust, "syntax-type", "#[derive(Debug)]"));
    assert!(has_token(&rust, "syntax-keyword", "pub"));
    assert!(has_token(&rust, "syntax-type", "'a"));
    assert!(has_token(&rust, "syntax-type", "println!"));

    let ts = tokens_for_language("ts", "@Injectable export readonly x: MyType = `ok`;");
    assert!(has_token(&ts, "syntax-type", "@Injectable"));
    assert!(has_token(&ts, "syntax-keyword", "readonly"));
    assert!(has_token(&ts, "syntax-type", "MyType"));
    assert!(has_token(&ts, "syntax-string", "`ok`"));

    let py = tokens_for_language("python", "@dataclass def run(x): return True # note");
    assert!(has_token(&py, "syntax-type", "@dataclass"));
    assert!(has_token(&py, "syntax-keyword", "def"));
    assert!(has_token(&py, "syntax-comment", "# note"));

    let go = tokens_for_language("go", "func main() { defer close(ch) }");
    assert!(has_token(&go, "syntax-keyword", "func"));
    assert!(has_token(&go, "syntax-keyword", "defer"));

    let sh = tokens_for_language("sh", "export PATH=\"${HOME}/bin\" # shell");
    assert!(has_token(&sh, "syntax-keyword", "export"));
    assert!(has_token(&sh, "syntax-comment", "# shell"));
    let sh_var = tokens_for_language("sh", "echo $HOME ${USER}");
    assert!(has_token(&sh_var, "syntax-type", "$HOME"));
    assert!(has_token(&sh_var, "syntax-type", "${USER}"));

    let sql = tokens_for_language("sql", "select id from sessions where id is not null -- q");
    assert!(has_token(&sql, "syntax-keyword", "select"));
    assert!(has_token(&sql, "syntax-comment", "-- q"));

    let cpp = tokens_for_language("cpp", "  #include <vector>");
    assert!(has_token(&cpp, "syntax-keyword", "#include"));
}

#[test]
fn highlights_json_yaml_toml_html_css_markdown_dockerfile_and_diff() {
    let json = tokens_for_language("json", "  \"enabled\": true, \"count\": 42");
    assert!(has_token(&json, "syntax-type", "\"enabled\""));
    assert!(has_token(&json, "syntax-keyword", "true"));
    assert!(has_token(&json, "syntax-number", "42"));

    let yaml = tokens_for_language("yaml", "  retries: 3 # max");
    assert!(has_token(&yaml, "syntax-type", "retries"));
    assert!(has_token(&yaml, "syntax-number", "3"));
    assert!(has_token(&yaml, "syntax-comment", "# max"));
    assert!(has_token(
        &tokens_for_language("yaml", "---"),
        "syntax-keyword",
        "---"
    ));

    let toml_sec = tokens_for_language("toml", "[workspace.package]");
    assert!(has_token(
        &toml_sec,
        "syntax-keyword",
        "[workspace.package]"
    ));
    let toml_kv = tokens_for_language("toml", "edition = \"2024\" # rust");
    assert!(has_token(&toml_kv, "syntax-type", "edition"));
    assert!(has_token(&toml_kv, "syntax-string", "\"2024\""));

    let html = tokens_for_language("html", "<!-- hi --><div class=\"card\">text</div>");
    assert!(has_token(&html, "syntax-comment", "<!-- hi -->"));
    assert!(has_token(&html, "syntax-keyword", "div"));
    assert!(has_token(&html, "syntax-type", "class"));
    assert!(has_token(&html, "syntax-string", "\"card\""));

    let css = tokens_for_language("css", "@media screen { color: #ff00aa; gap: 8px; }");
    assert!(has_token(&css, "syntax-keyword", "@media"));
    assert!(has_token(&css, "syntax-type", "color"));
    assert!(has_token(&css, "syntax-number", "#ff00aa"));

    let md_h = tokens_for_language("markdown", "## Section");
    assert!(has_token(&md_h, "syntax-keyword", "## Section"));
    let md_inline = tokens_for_language("md", "- use `cargo` **now**");
    assert!(has_token(&md_inline, "syntax-string", "`cargo`"));
    assert!(has_token(&md_inline, "syntax-type", "**now**"));

    let docker = tokens_for_language("dockerfile", "FROM rust:1.99 AS builder # base");
    assert!(has_token(&docker, "syntax-keyword", "FROM"));
    assert!(has_token(&docker, "syntax-keyword", "AS"));
    assert!(has_token(&docker, "syntax-comment", "# base"));
    let docker_env = tokens_for_language("dockerfile", "ENV PATH=${HOME}/bin");
    assert!(has_token(&docker_env, "syntax-keyword", "ENV"));
    assert!(has_token(&docker_env, "syntax-type", "${HOME}"));

    let diff = tokens_for_language("diff", "+added line");
    assert!(has_token(&diff, "syntax-diff-add", "+added line"));
}
