//! What the user means by the text typed in the address bar.

use std::net::IpAddr;

use crate::search::SearchEngine;

/// Turns the text into the URL of a site, or of a web search if it does not look like an address.
///
/// The result is not trusted: the engine still validates it before loading.
pub fn resolve(input: &str, engine: SearchEngine) -> String {
    let input = input.trim();
    // Same shortcut as other browsers, to search for something that looks like an address.
    if let Some(text) = input.strip_prefix('?') {
        return engine.url(text).into();
    }
    parse(input).unwrap_or_else(|| engine.url(input).into())
}

/// Turns the text into a URL if it looks like an address. The result is not trusted either.
pub fn parse(input: &str) -> Option<String> {
    let input = input.trim();
    if input.contains("://") {
        return Some(input.to_owned());
    }
    site_scheme(input).map(|scheme| format!("{scheme}://{input}"))
}

/// Scheme to use if the text is an address without one: secure, except on this machine, where
/// nothing goes through the network and servers are rarely set up for it.
fn site_scheme(input: &str) -> Option<&'static str> {
    // `name@site` is more likely to be an email address, or a trap: what comes before the `@` is
    // not where the address leads.
    if input.contains(|c: char| c.is_whitespace() || c == '@') {
        return None;
    }
    let end = input.find(['/', '?', '#']).unwrap_or(input.len());
    let (authority, rest) = input.split_at(end);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|c| c.is_ascii_digit()) => {
            (host, Some(port))
        }
        _ => (authority, None),
    };
    let address = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
        .parse::<IpAddr>();
    // Without brackets, `a::b` could be anything.
    let address = address
        .ok()
        .filter(|ip| ip.is_ipv4() || host.starts_with('['));
    let is_local_name =
        host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost");
    if is_local_name || address.is_some_and(|address| address.is_loopback()) {
        return Some("http");
    }
    // A single word is a search, unless something shows that it is a machine on the network.
    let is_site = address.is_some()
        || is_domain(host)
        || (is_host_name(host) && (port.is_some() || rest == "/"));
    is_site.then_some("https")
}

/// At least two parts, the last one being able to be a top-level domain: `3.14` is not a site.
fn is_domain(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    host.rsplit_once('.').is_some_and(|(start, end)| {
        let is_top_level = end.starts_with("xn--") || end.chars().all(char::is_alphabetic);
        is_host_name(start) && end.chars().count() >= 2 && is_top_level
    })
}

fn is_host_name(host: &str) -> bool {
    host.split('.').all(|part| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::validate_url;

    fn open(input: &str) -> String {
        resolve(input, SearchEngine::DuckDuckGo)
    }

    #[test]
    fn addresses_are_opened() {
        for (input, expected) in [
            ("example.com", "https://example.com"),
            (
                "  example.com/a b  ",
                "https://duckduckgo.com/?q=example.com%2Fa+b",
            ),
            ("example.com/a?b=c#d", "https://example.com/a?b=c#d"),
            ("example.com:8443/a", "https://example.com:8443/a"),
            ("sub.exemple.fr.", "https://sub.exemple.fr."),
            ("été.fr", "https://été.fr"),
            ("a.xn--p1ai", "https://a.xn--p1ai"),
            ("http://example.com", "http://example.com"),
            ("192.168.1.1", "https://192.168.1.1"),
            ("[2001:db8::1]:8080", "https://[2001:db8::1]:8080"),
            ("router/", "https://router/"),
            ("router:8080", "https://router:8080"),
            ("localhost", "http://localhost"),
            ("localhost:3000/a", "http://localhost:3000/a"),
            ("app.localhost", "http://app.localhost"),
            ("127.0.0.1:8000", "http://127.0.0.1:8000"),
            ("[::1]:8000", "http://[::1]:8000"),
        ] {
            assert_eq!(open(input), expected, "{input}");
        }
    }

    #[test]
    fn everything_else_is_searched_for() {
        for input in [
            "weather",
            "météo antananarivo",
            "what is example.com",
            "3.14",
            "1.2.3",
            "c++",
            "std::vec",
            "note: buy milk",
            "name@example.com",
            "bank.com@evil.com",
            "...",
            "a..b",
            "50%",
            "what?",
            "and/or",
        ] {
            let url = open(input);
            assert!(
                url.starts_with("https://duckduckgo.com/?q="),
                "{input}: {url}"
            );
        }
        assert_eq!(
            open("?example.com"),
            "https://duckduckgo.com/?q=example.com"
        );
    }

    #[test]
    fn dangerous_input_is_never_opened() {
        for input in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
            "about:config",
        ] {
            let url = open(input);
            let is_search = url.starts_with("https://duckduckgo.com/?q=");
            assert!(is_search || validate_url(&url).is_err(), "{input}: {url}");
        }
    }
}
