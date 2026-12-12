//! Bounded LaTeX math tokenizer and recursive-descent `MathML` emitter.

use super::symbols::{escape_xml, symbol_for_command};

const MAX_MATH_INPUT_BYTES: usize = 2_048;
const MAX_MATH_DEPTH: usize = 16;

/// Converts a bounded LaTeX math expression into sanitized native `MathML`.
pub fn latex_to_mathml(latex: &str, is_display: bool) -> Option<String> {
    let trimmed = latex.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_MATH_INPUT_BYTES {
        return None;
    }
    let tokens = tokenize(trimmed);
    let mut cursor = 0;
    let body = parse_sequence(&tokens, &mut cursor, 0, None)?;
    let display_attr = if is_display {
        r#" display="block""#
    } else {
        ""
    };
    Some(format!(
        r#"<math xmlns="http://www.w3.org/1998/Math/MathML"{display_attr} class="md-math"><mrow>{body}</mrow></math>"#
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Command(String),
    LBrace,
    RBrace,
    Caret,
    Underscore,
    Number(String),
    Ident(char),
    Op(char),
}

fn tokenize(input: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            c if c.is_whitespace() => {}
            '{' => out.push(Token::LBrace),
            '}' => out.push(Token::RBrace),
            '^' => out.push(Token::Caret),
            '_' => out.push(Token::Underscore),
            '\\' => {
                let mut cmd = String::new();
                if let Some(&next) = chars.peek() {
                    if next.is_ascii_alphabetic() {
                        while chars.peek().is_some_and(char::is_ascii_alphabetic) {
                            cmd.push(chars.next().unwrap_or_default());
                        }
                    } else {
                        cmd.push(chars.next().unwrap_or_default());
                    }
                }
                out.push(Token::Command(cmd));
            }
            c if c.is_ascii_digit() => {
                let mut num = String::from(c);
                while chars
                    .peek()
                    .is_some_and(|n| n.is_ascii_digit() || *n == '.')
                {
                    num.push(chars.next().unwrap_or_default());
                }
                out.push(Token::Number(num));
            }
            c if c.is_ascii_alphabetic() => out.push(Token::Ident(c)),
            c => out.push(Token::Op(c)),
        }
    }
    out
}

fn parse_sequence(
    tokens: &[Token],
    cursor: &mut usize,
    depth: usize,
    stop: Option<&Token>,
) -> Option<String> {
    if depth > MAX_MATH_DEPTH {
        return None;
    }
    let mut out = String::new();
    while *cursor < tokens.len() {
        if let Some(end_tok) = stop
            && &tokens[*cursor] == end_tok
        {
            *cursor += 1;
            break;
        }
        let atom = parse_atom(tokens, cursor, depth)?;
        out.push_str(&attach_scripts(atom, tokens, cursor, depth)?);
    }
    Some(out)
}

fn attach_scripts(
    base: String,
    tokens: &[Token],
    cursor: &mut usize,
    depth: usize,
) -> Option<String> {
    let mut sub: Option<String> = None;
    let mut sup: Option<String> = None;
    while *cursor < tokens.len() {
        match tokens[*cursor] {
            Token::Underscore if sub.is_none() => {
                *cursor += 1;
                sub = Some(parse_atom(tokens, cursor, depth + 1)?);
            }
            Token::Caret if sup.is_none() => {
                *cursor += 1;
                sup = Some(parse_atom(tokens, cursor, depth + 1)?);
            }
            _ => break,
        }
    }
    Some(match (sub, sup) {
        (Some(lo), Some(hi)) => format!("<msubsup>{base}{lo}{hi}</msubsup>"),
        (Some(lo), None) => format!("<msub>{base}{lo}</msub>"),
        (None, Some(hi)) => format!("<msup>{base}{hi}</msup>"),
        (None, None) => base,
    })
}

fn parse_atom(tokens: &[Token], cursor: &mut usize, depth: usize) -> Option<String> {
    if depth > MAX_MATH_DEPTH || *cursor >= tokens.len() {
        return None;
    }
    let tok = tokens[*cursor].clone();
    *cursor += 1;
    match tok {
        Token::LBrace => {
            let inner = parse_sequence(tokens, cursor, depth + 1, Some(&Token::RBrace))?;
            Some(format!("<mrow>{inner}</mrow>"))
        }
        Token::RBrace | Token::Caret | Token::Underscore => Some(String::new()),
        Token::Number(n) => Some(format!("<mn>{}</mn>", escape_xml(&n))),
        Token::Ident(c) => Some(format!("<mi>{c}</mi>")),
        Token::Op(c) => Some(format!("<mo>{}</mo>", escape_xml(&c.to_string()))),
        Token::Command(cmd) => parse_command(&cmd, tokens, cursor, depth),
    }
}

fn parse_command(cmd: &str, tokens: &[Token], cursor: &mut usize, depth: usize) -> Option<String> {
    match cmd {
        "frac" | "dfrac" | "tfrac" => {
            let num = parse_atom(tokens, cursor, depth + 1)?;
            let den = parse_atom(tokens, cursor, depth + 1)?;
            Some(format!("<mfrac>{num}{den}</mfrac>"))
        }
        "sqrt" => {
            let body = parse_atom(tokens, cursor, depth + 1)?;
            Some(format!("<msqrt>{body}</msqrt>"))
        }
        "text" | "mathrm" | "operatorname" => {
            let text = read_group_text(tokens, cursor);
            Some(format!("<mtext>{}</mtext>", escape_xml(&text)))
        }
        "mathbf" | "boldsymbol" => {
            let body = parse_atom(tokens, cursor, depth + 1)?;
            Some(format!(r#"<mrow mathvariant="bold">{body}</mrow>"#))
        }
        "left" | "right" => {
            if *cursor < tokens.len() {
                if let Token::Op(c) = tokens[*cursor] {
                    *cursor += 1;
                    if c == '.' {
                        return Some(String::new());
                    }
                    return Some(format!("<mo>{}</mo>", escape_xml(&c.to_string())));
                }
                if let Token::Command(next) = &tokens[*cursor] {
                    let sym = next.clone();
                    *cursor += 1;
                    return Some(format!("<mo>{}</mo>", escape_xml(&sym)));
                }
            }
            Some(String::new())
        }
        "quad" | "," | ";" | " " => Some("<mspace width=\"0.4em\"/>".to_owned()),
        other => {
            if let Some(symbol) = symbol_for_command(other) {
                Some(symbol.to_owned())
            } else {
                Some(format!("<mi>{}</mi>", escape_xml(other)))
            }
        }
    }
}

fn read_group_text(tokens: &[Token], cursor: &mut usize) -> String {
    let mut text = String::new();
    if *cursor >= tokens.len() {
        return text;
    }
    if tokens[*cursor] == Token::LBrace {
        *cursor += 1;
        while *cursor < tokens.len() {
            match &tokens[*cursor] {
                Token::RBrace => {
                    *cursor += 1;
                    break;
                }
                Token::Ident(c) | Token::Op(c) => {
                    text.push(*c);
                    *cursor += 1;
                }
                Token::Number(n) => {
                    text.push_str(n);
                    *cursor += 1;
                }
                Token::Command(c) => {
                    text.push_str(c);
                    *cursor += 1;
                }
                _ => *cursor += 1,
            }
        }
    }
    text
}
