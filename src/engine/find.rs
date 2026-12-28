//! Search in the text of a page.

use std::ops::Range;

/// Where the search is, to be shown to the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindResult {
    /// Number of the match being shown, from 1. Zero if there is none.
    pub current: usize,
    pub total: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindStep {
    /// Stay on the current match if it still fits.
    Stay,
    Next,
    Previous,
}

/// Separates the blocks of a page, such as paragraphs: a match cannot go over it.
const BLOCK_END: char = '\0';

/// Positions of `searched` in `text`, in UTF-16 units as in the scripts. Ignores the case, the
/// accents and the amount of white space. Matches do not overlap.
pub(super) fn find_all(text: &str, searched: &str) -> Vec<Range<usize>> {
    let searched: Vec<char> = fold(searched.trim()).map(|(c, _)| c).collect();
    let Some(first) = searched.first() else {
        return Vec::new();
    };
    let text: Vec<(char, Range<usize>)> = fold(text).collect();
    let mut matches = Vec::new();
    let mut index = 0;
    while index + searched.len() <= text.len() {
        let candidate = &text[index..index + searched.len()];
        let is_match = candidate[0].0 == *first
            && candidate
                .iter()
                .zip(&searched)
                .all(|((c, _), s)| c == s && *c != BLOCK_END);
        if is_match {
            matches.push(candidate[0].1.start..candidate[searched.len() - 1].1.end);
            index += searched.len();
        } else {
            index += 1;
        }
    }
    matches
}

/// Characters to compare, with the position of the ones they come from.
fn fold(text: &str) -> impl Iterator<Item = (char, Range<usize>)> {
    let mut end = 0;
    let mut after_space = false;
    text.chars()
        .filter_map(move |c| {
            let start = end;
            end += c.len_utf16();
            let is_space = c.is_whitespace();
            let is_repeated = is_space && std::mem::replace(&mut after_space, is_space);
            after_space = is_space;
            // Soft hyphens are invisible, and accents may come after their letter.
            let is_ignored = is_repeated || matches!(c, '\u{ad}' | '\u{300}'..='\u{36f}');
            (!is_ignored).then_some((if is_space { ' ' } else { c }, start..end))
        })
        .flat_map(|(c, range)| {
            c.to_lowercase()
                .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
                .map(move |c| (without_accent(c), range.clone()))
        })
}

fn without_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'š' | 'ş' | 'ș' => 's',
        'ť' | 'ţ' | 'ț' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        '’' | '‘' => '\'',
        '“' | '”' => '"',
        c => c,
    }
}

/// Index of the match to show. `position` is where the last one was, or what the user sees.
pub(super) fn choose(
    matches: &[Range<usize>],
    position: usize,
    was_shown: bool,
    step: FindStep,
) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let following = matches.partition_point(|found| found.start < position);
    let is_there = matches
        .get(following)
        .is_some_and(|found| found.start == position);
    let count = matches.len();
    Some(
        match step {
            FindStep::Next if was_shown && is_there => following + 1,
            FindStep::Previous => following + count - 1,
            _ => following,
        } % count,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_ignore_case_accents_and_spaces() {
        for (text, searched, expected) in [
            ("Été, ete, ÉTÉ", "ete", vec![(0, 3), (5, 8), (10, 13)]),
            ("e\u{301}te\u{301}!", "été", vec![(0, 4)]),
            ("one\n   two", "one two", vec![(0, 10)]),
            ("one\0two", "one two", vec![]),
            ("one\0two", "e\0t", vec![]),
            ("aaaa", "aa", vec![(0, 2), (2, 4)]),
            // Outside of the basic plane: two units.
            ("🦀 rust", "RUST", vec![(3, 7)]),
            ("l’eau", "l'eau", vec![(0, 5)]),
            ("text", "  ", vec![]),
            ("", "a", vec![]),
        ] {
            let found = find_all(text, searched).into_iter();
            let found: Vec<_> = found.map(|range| (range.start, range.end)).collect();
            assert_eq!(found, expected, "{text:?} {searched:?}");
        }
    }

    #[test]
    fn steps_go_around() {
        let matches = [2..4, 6..8, 9..10];
        let choose = |position, was_shown, step| choose(&matches, position, was_shown, step);
        assert_eq!(choose(0, false, FindStep::Stay), Some(0));
        assert_eq!(choose(6, true, FindStep::Stay), Some(1));
        assert_eq!(choose(6, true, FindStep::Next), Some(2));
        assert_eq!(choose(9, true, FindStep::Next), Some(0));
        assert_eq!(choose(2, true, FindStep::Previous), Some(2));
        // The page moved, or nothing was shown yet.
        assert_eq!(choose(5, true, FindStep::Next), Some(1));
        assert_eq!(choose(6, false, FindStep::Next), Some(1));
        assert_eq!(choose(50, false, FindStep::Stay), Some(0));
        assert_eq!(super::choose(&[], 0, false, FindStep::Next), None);
    }
}
