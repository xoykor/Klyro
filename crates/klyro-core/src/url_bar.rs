use crate::config::SearchEngine;
use url::Url;

/// Codifica um termo de pesquisa para query string HTTP (`application/x-www-form-urlencoded`).
fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Resolve o texto digitado na barra de endereço para uma URL navegável ou busca no mecanismo padrão (Bing).
pub fn resolve_input(raw: &str, engine: SearchEngine) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return engine.search_url("");
    }

    // URLs internas / esquemas já explícitos.
    if let Some(scheme_sep) = trimmed.find("://") {
        let scheme = &trimmed[..scheme_sep];
        if !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            && Url::parse(trimmed).is_ok()
        {
            return trimmed.to_string();
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("about:") || lower.starts_with("file:") || lower.starts_with("data:") {
        return trimmed.to_string();
    }

    let has_whitespace = trimmed.chars().any(char::is_whitespace);
    if !has_whitespace {
        // Endereço local (localhost, IPv4, [IPv6], host:porta)
        if lower == "localhost"
            || lower.starts_with("localhost:")
            || lower.starts_with("localhost/")
            || lower.starts_with("127.")
            || lower.starts_with("[::1]")
        {
            return format!("http://{trimmed}");
        }

        // Domínio aparente (ex: youtube.com, github.com/rust-lang)
        if let Some((host_part, _)) = trimmed.split_once('/').or(Some((trimmed, "")))
            && host_part.contains('.')
            && !host_part.starts_with('.')
            && !host_part.ends_with('.')
        {
            let candidate = format!("https://{trimmed}");
            if Url::parse(&candidate).is_ok() {
                return candidate;
            }
        }
    }

    engine.search_url(&percent_encode_query(trimmed))
}

/// Extrai a origem exata (`scheme://host[:port]`) usada para isolamento de credenciais.
pub fn extract_origin(url_str: &str) -> Option<String> {
    let parsed = Url::parse(url_str).ok()?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let host = parsed.host_str()?;
    match parsed.port() {
        Some(port) => Some(format!("{scheme}://{host}:{port}")),
        None => Some(format!("{scheme}://{host}")),
    }
}

/// Extrai o host em minúsculas (ex: `www.youtube.com`) para allowlist do adblock e rótulos de aba.
pub fn extract_host(url_str: &str) -> Option<String> {
    let parsed = Url::parse(url_str).ok()?;
    parsed.host_str().map(|h| h.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_search_to_bing() {
        let out = resolve_input("rust navegador rápido", SearchEngine::Bing);
        assert!(out.starts_with("https://www.bing.com/search?q=rust+navegador+"));
    }

    #[test]
    fn resolves_domain_to_https() {
        assert_eq!(
            resolve_input("youtube.com", SearchEngine::Bing),
            "https://youtube.com"
        );
        assert_eq!(
            resolve_input("localhost:8080/app", SearchEngine::Bing),
            "http://localhost:8080/app"
        );
    }

    #[test]
    fn preserves_explicit_url() {
        assert_eq!(
            resolve_input("https://example.org/test?a=1", SearchEngine::Bing),
            "https://example.org/test?a=1"
        );
    }

    #[test]
    fn extracts_exact_origin() {
        assert_eq!(
            extract_origin("https://accounts.google.com/signin?x=1").as_deref(),
            Some("https://accounts.google.com")
        );
        assert_eq!(
            extract_origin("http://localhost:3000/login").as_deref(),
            Some("http://localhost:3000")
        );
        assert_eq!(extract_origin("about:blank"), None);
    }
}
