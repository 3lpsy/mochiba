use super::*;
use crate::voice::{MAX_TTS_TEXT_BYTES, MAX_TTS_TEXT_CHARS};

#[test]
fn strips_and_collapses_fenced_code_blocks_including_unclosed() {
    let input = "\
Here is the patch:

```rust
fn main() {
    println!(\"hi\");
}
```

~~~sh
echo second
~~~

And an unclosed block:

```python
print(1)
";
    let skipped = sanitize_for_speech(input, SpeechTextOptions::default());
    assert_eq!(
        skipped,
        "Here is the patch:\n\nCode block omitted.\n\nAnd an unclosed block:\n\nCode block omitted."
    );

    let kept = sanitize_for_speech(
        "Intro\n\n```rust\nlet x = 1;\n```\n\nDone.",
        SpeechTextOptions {
            skip_code_blocks: false,
            ..SpeechTextOptions::default()
        },
    );
    assert_eq!(kept, "Intro\n\nlet x = 1;\n\nDone.");
}

#[test]
fn strips_markdown_preserving_snake_case_and_adding_heading_pauses() {
    let input = "\
## Build Summary

> - [x] Updated `my_snake_case_var` and **bold** _italic_ ~~old~~ text.
> - See [the docs](https://docs.example.invalid/a_(b)) and ![status icon](https://img.example.invalid/ok.png).
> - Bare link https://example.invalid/foo/bar.

---

<span>Clean</span> text with \x07bell.
";
    let cleaned = sanitize_for_speech(input, SpeechTextOptions::default());
    assert!(cleaned.contains("Build Summary."));
    assert!(cleaned.contains("my_snake_case_var"));
    assert!(cleaned.contains("bold italic old text."));
    assert!(cleaned.contains("See the docs and status icon."));
    assert!(!cleaned.contains("https://"));
    assert!(!cleaned.contains("<span>"));
    assert!(!cleaned.contains('\x07'));
    assert!(cleaned.contains("Clean text with bell."));
}

#[test]
fn summarizes_wide_tables_and_reads_compact_tables() {
    let compact = "\
| Key | Value |
| --- | --- |
| Port | 8080 |
";
    let spoken_compact = sanitize_for_speech(compact, SpeechTextOptions::default());
    assert_eq!(spoken_compact, "Key, Value. Port, 8080.");

    let wide = "\
| Col | Val |
| --- | --- |
| A | 1 |
| B | 2 |
| C | 3 |
| D | 4 |
";
    let spoken_wide = sanitize_for_speech(wide, SpeechTextOptions::default());
    assert_eq!(spoken_wide, "Table omitted.");
}

#[test]
fn chunking_keeps_first_chunk_crisp_and_preserves_decimals_and_semver() {
    let input = "Release v0.3.0 passed with latency 3.14 ms. \
This second sentence gives additional context about the verification run and its metrics. \
This third sentence explains that all targeted crates compiled cleanly with zero warnings and full test coverage across every module in the workspace.";
    let chunks = chunk_for_speech(
        input,
        SpeechTextOptions {
            max_chunk_chars: 220,
            ..SpeechTextOptions::default()
        },
    );
    assert!(chunks.len() >= 2);
    assert!(chunks[0].chars().count() <= DEFAULT_FIRST_SPEECH_CHUNK_CHARS);
    assert!(chunks[0].contains("v0.3.0"));
    assert!(chunks[0].contains("3.14 ms."));
    for chunk in &chunks {
        assert_ne!(chunk, "");
        assert!(chunk.chars().count() <= MAX_TTS_TEXT_CHARS);
        assert!(chunk.len() <= MAX_TTS_TEXT_BYTES);
    }
}

#[test]
fn chunking_handles_unpunctuated_and_multibyte_utf8_text() {
    let clause_text =
        "first clause here, second clause here, third clause here, fourth clause here";
    let chunks = chunk_for_speech(
        clause_text,
        SpeechTextOptions {
            max_chunk_chars: 30,
            ..SpeechTextOptions::default()
        },
    );
    assert!(chunks.len() >= 3);
    assert!(
        chunks
            .iter()
            .all(|c| !c.is_empty() && c.chars().count() <= 30)
    );

    let multibyte = "🚀漢字テスト".repeat(40);
    let mb_chunks = chunk_for_speech(
        &multibyte,
        SpeechTextOptions {
            max_chunk_chars: 25,
            ..SpeechTextOptions::default()
        },
    );
    assert!(mb_chunks.len() >= 8);
    for chunk in &mb_chunks {
        assert_ne!(chunk, "");
        assert!(chunk.chars().count() <= 25);
        assert!(chunk.len() <= MAX_TTS_TEXT_BYTES);
    }
}

#[test]
fn truncates_oversized_text_with_speech_cue() {
    let huge = "Hello world. ".repeat(1500);
    let opts = SpeechTextOptions {
        max_total_chars: 300,
        ..SpeechTextOptions::default()
    };
    let sanitized = sanitize_for_speech(&huge, opts);
    assert!(sanitized.chars().count() <= 300);
    assert!(sanitized.ends_with("Response truncated for speech."));
}

#[test]
fn handles_pathological_unclosed_delimiters_in_linear_time() {
    let opts = SpeechTextOptions {
        max_total_chars: 200,
        ..SpeechTextOptions::default()
    };
    for payload in [
        "`".repeat(50_000),
        "<a".repeat(25_000),
        "[a](b".repeat(12_000),
        "*a ".repeat(20_000),
        "_a ".repeat(20_000),
    ] {
        let cleaned = sanitize_for_speech(&payload, opts);
        assert!(cleaned.chars().count() <= 200);
        assert_ne!(cleaned, "");
    }
}
