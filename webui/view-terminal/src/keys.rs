pub fn encode(key: &str, control: bool, alt: bool) -> Option<Vec<u8>> {
    let bytes = match key {
        "Enter" => b"\r".to_vec(),
        "Backspace" => vec![127],
        "Tab" => vec![9],
        "Escape" => vec![27],
        "ArrowUp" => b"\x1b[A".to_vec(),
        "ArrowDown" => b"\x1b[B".to_vec(),
        "ArrowRight" => b"\x1b[C".to_vec(),
        "ArrowLeft" => b"\x1b[D".to_vec(),
        "Home" => b"\x1b[H".to_vec(),
        "End" => b"\x1b[F".to_vec(),
        "Delete" => b"\x1b[3~".to_vec(),
        "PageUp" => b"\x1b[5~".to_vec(),
        "PageDown" => b"\x1b[6~".to_vec(),
        value if control && value.len() == 1 && value.as_bytes()[0].is_ascii_alphabetic() => {
            vec![value.as_bytes()[0].to_ascii_uppercase() - b'@']
        }
        value if value.chars().count() == 1 && !control => value.as_bytes().to_vec(),
        _ => return None,
    };
    if alt {
        Some([vec![27], bytes].concat())
    } else {
        Some(bytes)
    }
}
#[cfg(test)]
#[path = "tests.rs"]
mod tests;
