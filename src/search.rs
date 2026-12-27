//! Web search.

use url::Url;

/// Search engines to choose from. Only those whose results are displayed correctly: the others ask
/// to prove that the user is not a robot, or show nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchEngine {
    Google,
    Bing,
    /// Does not track its users, and works without scripts.
    #[default]
    DuckDuckGo,
    Brave,
    Startpage,
}

impl SearchEngine {
    pub const ALL: [Self; 5] = [
        Self::Google,
        Self::Bing,
        Self::DuckDuckGo,
        Self::Brave,
        Self::Startpage,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Bing => "Bing",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Brave => "Brave Search",
            Self::Startpage => "Startpage",
        }
    }

    /// Identifies the engine in the settings. Must not change.
    pub fn id(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Bing => "bing",
            Self::DuckDuckGo => "duckduckgo",
            Self::Brave => "brave",
            Self::Startpage => "startpage",
        }
    }

    /// Address of the results for `text`.
    pub fn url(self, text: &str) -> Url {
        let (address, parameter) = match self {
            Self::Google => ("https://www.google.com/search", "q"),
            Self::Bing => ("https://www.bing.com/search", "q"),
            Self::DuckDuckGo => ("https://duckduckgo.com/", "q"),
            Self::Brave => ("https://search.brave.com/search", "q"),
            Self::Startpage => ("https://www.startpage.com/sp/search", "query"),
        };
        let mut url = Url::parse(address).expect("the addresses above are valid");
        url.query_pairs_mut().append_pair(parameter, text.trim());
        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_cannot_change_the_address() {
        let url = SearchEngine::DuckDuckGo.url(" a&b=c #d ");
        assert_eq!(url.as_str(), "https://duckduckgo.com/?q=a%26b%3Dc+%23d");
    }

    #[test]
    fn every_engine_receives_the_text() {
        for engine in SearchEngine::ALL {
            let url = engine.url("two words");
            assert_eq!(url.scheme(), "https");
            let text = url.query_pairs().next().map(|(_, value)| value);
            assert_eq!(text.as_deref(), Some("two words"), "{engine:?}");
        }
    }
}
