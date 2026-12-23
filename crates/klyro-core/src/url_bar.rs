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

/// Verifica se a URL usa um protocolo externo seguro (ex.: `magnet:`, `mailto:`, `steam:`)
/// permitido para encaminhamento ao aplicativo padrão do sistema via `xdg-open`.
pub fn is_external_protocol_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 || trimmed.chars().any(char::is_control) {
        return false;
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    matches!(
        parsed.scheme(),
        "magnet" | "mailto" | "steam" | "tg" | "discord" | "spotify" | "vscode" | "irc" | "ircs"
    )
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
        let lower_scheme = scheme.to_ascii_lowercase();
        if matches!(
            lower_scheme.as_str(),
            "http" | "https" | "ftp" | "file" | "about" | "klyro"
        ) && !scheme.is_empty()
            && Url::parse(trimmed).is_ok()
        {
            return trimmed.to_string();
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("about:")
        || lower.starts_with("file:")
        || lower.starts_with("klyro:")
        || is_external_protocol_url(trimmed)
    {
        return trimmed.to_string();
    }

    let has_whitespace = trimmed.chars().any(char::is_whitespace);
    if !has_whitespace {
        // Separa host/porta de path, query e fragment para evitar falsos positivos (ex.: `foo?a.b`).
        let authority = trimmed
            .split(['/', '?', '#'])
            .next()
            .unwrap_or(trimmed);
        let auth_lower = authority.to_ascii_lowercase();

        // Ignora e-mails (ex.: `user@example.com`) e números decimais (ex.: `3.14`), mas aceita IPs válidos.
        let looks_like_email = authority.contains('@');
        let (host_only, has_port) = if let Some(rest) = authority.strip_prefix('[') {
            if let Some((ip6, tail)) = rest.split_once(']') {
                (ip6, tail.starts_with(':'))
            } else {
                (authority, false)
            }
        } else if let Some((h, p)) = authority.rsplit_once(':')
            && !p.is_empty()
            && p.bytes().all(|b| b.is_ascii_digit())
        {
            (h, true)
        } else {
            (authority, false)
        };

        let ip_opt = host_only.parse::<std::net::IpAddr>().ok();
        let looks_like_number = ip_opt.is_none()
            && authority
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'.');

        if !looks_like_email && !looks_like_number && !authority.is_empty() {
            let is_private_or_loopback_ip = matches!(
                ip_opt,
                Some(std::net::IpAddr::V4(v4)) if v4.is_loopback() || v4.is_private() || v4.is_link_local()
            ) || matches!(
                ip_opt,
                Some(std::net::IpAddr::V6(v6)) if v6.is_loopback()
            );

            if auth_lower == "localhost"
                || auth_lower.starts_with("localhost:")
                || is_private_or_loopback_ip
                || (has_port && !host_only.is_empty())
            {
                let candidate = format!("http://{trimmed}");
                if Url::parse(&candidate).is_ok() {
                    return candidate;
                }
            }

            // Domínio aparente (ex.: youtube.com, github.com/rust-lang)
            if host_only.contains('.')
                && !host_only.starts_with('.')
                && !host_only.ends_with('.')
            {
                let candidate = format!("https://{trimmed}");
                if Url::parse(&candidate).is_ok() {
                    return candidate;
                }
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

    #[test]
    fn rejects_javascript_and_false_positive_domains() {
        assert!(
            resolve_input("javascript://%0aalert(1)", SearchEngine::Bing)
                .starts_with("https://www.bing.com/search?q=")
        );
        assert!(
            resolve_input("3.14", SearchEngine::Bing).starts_with("https://www.bing.com/search?q=")
        );
        assert!(
            resolve_input("user@example.com", SearchEngine::Bing)
                .starts_with("https://www.bing.com/search?q=")
        );
        assert_eq!(
            resolve_input("127.example.com", SearchEngine::Bing),
            "https://127.example.com"
        );
        assert_eq!(
            resolve_input("192.168.1.1", SearchEngine::Bing),
            "http://192.168.1.1"
        );
        assert_eq!(
            resolve_input("myserver:8080", SearchEngine::Bing),
            "http://myserver:8080"
        );
    }

    #[test]
    fn validates_external_protocol_urls() {
        let magnet = "magnet:?xt=urn:btih:0123456789abcdef&dn=Ubuntu";
        assert!(is_external_protocol_url(magnet));
        assert_eq!(resolve_input(magnet, SearchEngine::Bing), magnet);
        assert!(is_external_protocol_url("mailto:test@example.com"));
        assert!(!is_external_protocol_url("javascript:alert(1)"));
        assert!(!is_external_protocol_url("file:///etc/passwd"));
        assert!(!is_external_protocol_url("magnet:?xt=abc\nfoo"));
    }
}
