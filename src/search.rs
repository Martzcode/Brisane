//! Web search.

use url::Url;

/// Does not track its users, and works without scripts.
const ENGINE: &str = "https://duckduckgo.com/";

pub fn search_url(text: &str) -> Url {
    let mut url = Url::parse(ENGINE).expect("the address of the search engine is valid");
    url.query_pairs_mut().append_pair("q", text.trim());
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_cannot_change_the_address() {
        let url = search_url(" a&b=c #d ");
        assert_eq!(url.as_str(), "https://duckduckgo.com/?q=a%26b%3Dc+%23d");
    }
}
