/// Normalizes user input from the address bar into a navigable URI.
pub fn normalize_input(input: &str, search_engine_template: &str, homepage: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return homepage.to_string();
    }

    if has_scheme(trimmed) {
        return trimmed.to_string();
    }

    if !trimmed.contains(' ') {
        if trimmed == "localhost" || trimmed.starts_with("localhost:") || trimmed.starts_with("localhost/") {
            return format!("http://{trimmed}");
        }
        if trimmed.contains('.') {
            return format!("https://{trimmed}");
        }
    }

    let encoded = percent_encode(trimmed);
    if search_engine_template.contains("%s") {
        search_engine_template.replace("%s", &encoded)
    } else {
        format!("{search_engine_template}{encoded}")
    }
}

pub fn has_scheme(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("about:")
        || lower.starts_with("broski://")
        || lower.starts_with("data:")
}

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = "https://duckduckgo.com/?q=%s";
    const HOME: &str = "https://duckduckgo.com";

    #[test]
    fn normalizes_urls_and_queries() {
        assert_eq!(normalize_input("", SEARCH, HOME), HOME);
        assert_eq!(normalize_input("https://rust-lang.org", SEARCH, HOME), "https://rust-lang.org");
        assert_eq!(normalize_input("about:blank", SEARCH, HOME), "about:blank");
        assert_eq!(
            normalize_input("broski://downloads", SEARCH, HOME),
            "broski://downloads"
        );
        assert_eq!(normalize_input("example.com", SEARCH, HOME), "https://example.com");
        assert_eq!(normalize_input("localhost:8080/test", SEARCH, HOME), "http://localhost:8080/test");
        assert_eq!(
            normalize_input("rust gtk4 webkit6", SEARCH, HOME),
            "https://duckduckgo.com/?q=rust+gtk4+webkit6"
        );
    }
}
