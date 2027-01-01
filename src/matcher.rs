//! Fuzzy/prefix/exact/regex matching with highlight positions.

use regex_lite::RegexBuilder;
use serde::Deserialize;

use crate::entry::ModeId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum MatchMode {
    #[default]
    Fuzzy,
    Prefix,
    Exact,
    Regex,
}

impl MatchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            MatchMode::Fuzzy => "fuzzy",
            MatchMode::Prefix => "prefix",
            MatchMode::Exact => "exact",
            MatchMode::Regex => "regex",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fuzzy" => Some(MatchMode::Fuzzy),
            "prefix" => Some(MatchMode::Prefix),
            "exact" => Some(MatchMode::Exact),
            "regex" => Some(MatchMode::Regex),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum CaseMode {
    #[default]
    Smart,
    Insensitive,
    Sensitive,
}

impl CaseMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "smart" | "smart-case" => Some(CaseMode::Smart),
            "insensitive" | "ignore-case" => Some(CaseMode::Insensitive),
            "sensitive" => Some(CaseMode::Sensitive),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchResult {
    pub score: i32,
    /// Indices into the haystack's `chars()` iterator.
    pub positions: Vec<u32>,
}

fn chars_equal(a: char, b: char, case_sensitive: bool) -> bool {
    if case_sensitive {
        a == b
    } else if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        a.to_lowercase().eq(b.to_lowercase())
    }
}

fn is_boundary(c: char) -> bool {
    matches!(
        c,
        '/' | '\\' | ' ' | '_' | '-' | '.' | ':' | '@' | ',' | '(' | '[' | '{'
    ) || !c.is_alphanumeric()
}

/// Result of folding one input character: up to two output characters.
/// `len == 0` means the character is dropped (combining mark, tatweel, or
/// zero-width/bidi format character).
struct Folded {
    chars: [char; 2],
    len: u8,
}

fn fold_one(c: char) -> Folded {
    Folded {
        chars: [c, '\0'],
        len: 1,
    }
}

fn fold_two(a: char, b: char) -> Folded {
    Folded {
        chars: [a, b],
        len: 2,
    }
}

fn fold_none() -> Folded {
    Folded {
        chars: ['\0', '\0'],
        len: 0,
    }
}

/// Hand-written, allocation-free Unicode folding for `--normalize-match`.
///
/// Arabic: alef with hamza/madda/wasla (above or below) and alef wasla fold to
/// plain alef; alef maqsura folds to ya; ta marbuta folds to ha; tatweel,
/// tashkeel/Quranic marks, generic combining marks (U+0300..U+036F), and
/// zero-width/bidi format characters are dropped.
///
/// Latin: precomposed letters from Latin-1 Supplement and Latin Extended-A
/// fold to their base ASCII letter with case preserved (`É` -> `E`, `é` ->
/// `e`); `ß` -> `ss`, `æ` -> `ae`, `œ` -> `oe` (and the uppercase
/// ligatures) produce two characters.
///
/// Case folding still happens separately in `chars_equal` when the match is
/// case-insensitive.
fn fold_char(c: char) -> Folded {
    match c {
        // Arabic letter variants.
        '\u{0622}' | '\u{0623}' | '\u{0625}' | '\u{0671}' => fold_one('\u{0627}'),
        '\u{0649}' => fold_one('\u{064A}'),
        '\u{0629}' => fold_one('\u{0647}'),
        // Tatweel, tashkeel/harakat, superscript alef and Quranic marks.
        '\u{0640}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06ED}' => fold_none(),
        // Generic combining diacritical marks.
        '\u{0300}'..='\u{036F}' => fold_none(),
        // Zero-width and bidi formatting characters.
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' => fold_none(),
        // Latin-1 Supplement letters.
        '\u{00C0}'..='\u{00C5}' => fold_one('A'),
        '\u{00C6}' => fold_two('A', 'E'),
        '\u{00C7}' => fold_one('C'),
        '\u{00C8}'..='\u{00CB}' => fold_one('E'),
        '\u{00CC}'..='\u{00CF}' => fold_one('I'),
        '\u{00D0}' => fold_one('D'),
        '\u{00D1}' => fold_one('N'),
        '\u{00D2}'..='\u{00D6}' | '\u{00D8}' => fold_one('O'),
        '\u{00D9}'..='\u{00DC}' => fold_one('U'),
        '\u{00DD}' => fold_one('Y'),
        '\u{00DE}' => fold_two('T', 'H'),
        '\u{00DF}' => fold_two('s', 's'),
        '\u{00E0}'..='\u{00E5}' => fold_one('a'),
        '\u{00E6}' => fold_two('a', 'e'),
        '\u{00E7}' => fold_one('c'),
        '\u{00E8}'..='\u{00EB}' => fold_one('e'),
        '\u{00EC}'..='\u{00EF}' => fold_one('i'),
        '\u{00F0}' => fold_one('d'),
        '\u{00F1}' => fold_one('n'),
        '\u{00F2}'..='\u{00F6}' | '\u{00F8}' => fold_one('o'),
        '\u{00F9}'..='\u{00FC}' => fold_one('u'),
        '\u{00FD}' | '\u{00FF}' => fold_one('y'),
        '\u{00FE}' => fold_two('t', 'h'),
        // Latin Extended-A letters.
        '\u{0100}' | '\u{0102}' | '\u{0104}' => fold_one('A'),
        '\u{0101}' | '\u{0103}' | '\u{0105}' => fold_one('a'),
        '\u{0106}' | '\u{0108}' | '\u{010A}' | '\u{010C}' => fold_one('C'),
        '\u{0107}' | '\u{0109}' | '\u{010B}' | '\u{010D}' => fold_one('c'),
        '\u{010E}' | '\u{0110}' => fold_one('D'),
        '\u{010F}' | '\u{0111}' => fold_one('d'),
        '\u{0112}' | '\u{0114}' | '\u{0116}' | '\u{0118}' | '\u{011A}' => fold_one('E'),
        '\u{0113}' | '\u{0115}' | '\u{0117}' | '\u{0119}' | '\u{011B}' => fold_one('e'),
        '\u{011C}' | '\u{011E}' | '\u{0120}' | '\u{0122}' => fold_one('G'),
        '\u{011D}' | '\u{011F}' | '\u{0121}' | '\u{0123}' => fold_one('g'),
        '\u{0124}' | '\u{0126}' => fold_one('H'),
        '\u{0125}' | '\u{0127}' => fold_one('h'),
        '\u{0128}' | '\u{012A}' | '\u{012C}' | '\u{012E}' | '\u{0130}' => fold_one('I'),
        '\u{0129}' | '\u{012B}' | '\u{012D}' | '\u{012F}' | '\u{0131}' => fold_one('i'),
        '\u{0132}' => fold_two('I', 'J'),
        '\u{0133}' => fold_two('i', 'j'),
        '\u{0134}' => fold_one('J'),
        '\u{0135}' => fold_one('j'),
        '\u{0136}' => fold_one('K'),
        '\u{0137}' | '\u{0138}' => fold_one('k'),
        '\u{0139}' | '\u{013B}' | '\u{013D}' | '\u{013F}' | '\u{0141}' => fold_one('L'),
        '\u{013A}' | '\u{013C}' | '\u{013E}' | '\u{0140}' | '\u{0142}' => fold_one('l'),
        '\u{0143}' | '\u{0145}' | '\u{0147}' | '\u{014A}' => fold_one('N'),
        '\u{0144}' | '\u{0146}' | '\u{0148}' | '\u{0149}' | '\u{014B}' => fold_one('n'),
        '\u{014C}' | '\u{014E}' | '\u{0150}' => fold_one('O'),
        '\u{014D}' | '\u{014F}' | '\u{0151}' => fold_one('o'),
        '\u{0152}' => fold_two('O', 'E'),
        '\u{0153}' => fold_two('o', 'e'),
        '\u{0154}' | '\u{0156}' | '\u{0158}' => fold_one('R'),
        '\u{0155}' | '\u{0157}' | '\u{0159}' => fold_one('r'),
        '\u{015A}' | '\u{015C}' | '\u{015E}' | '\u{0160}' => fold_one('S'),
        '\u{015B}' | '\u{015D}' | '\u{015F}' | '\u{0161}' | '\u{017F}' => fold_one('s'),
        '\u{0162}' | '\u{0164}' | '\u{0166}' => fold_one('T'),
        '\u{0163}' | '\u{0165}' | '\u{0167}' => fold_one('t'),
        '\u{0168}' | '\u{016A}' | '\u{016C}' | '\u{016E}' | '\u{0170}' | '\u{0172}' => {
            fold_one('U')
        }
        '\u{0169}' | '\u{016B}' | '\u{016D}' | '\u{016F}' | '\u{0171}' | '\u{0173}' => {
            fold_one('u')
        }
        '\u{0174}' => fold_one('W'),
        '\u{0175}' => fold_one('w'),
        '\u{0176}' | '\u{0178}' => fold_one('Y'),
        '\u{0177}' => fold_one('y'),
        '\u{0179}' | '\u{017B}' | '\u{017D}' => fold_one('Z'),
        '\u{017A}' | '\u{017C}' | '\u{017E}' => fold_one('z'),
        '\u{1E9E}' => fold_two('S', 'S'),
        _ => fold_one(c),
    }
}

/// Yields `(folded_char, original_char_index)` pairs for a haystack. All
/// positions produced by matching come from the second element, so they stay
/// valid indices into the original `chars()` iterator even when characters are
/// dropped or expand to two characters.
struct FoldedChars<'a> {
    chars: std::iter::Enumerate<std::str::Chars<'a>>,
    pending: Option<(char, u32)>,
}

impl Iterator for FoldedChars<'_> {
    type Item = (char, u32);

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(pending) = self.pending.take() {
            return Some(pending);
        }
        loop {
            let (index, c) = self.chars.next()?;
            let folded = fold_char(c);
            match folded.len {
                0 => continue,
                1 => return Some((folded.chars[0], index as u32)),
                _ => {
                    self.pending = Some((folded.chars[1], index as u32));
                    return Some((folded.chars[0], index as u32));
                }
            }
        }
    }
}

fn folded_chars(text: &str) -> FoldedChars<'_> {
    FoldedChars {
        chars: text.chars().enumerate(),
        pending: None,
    }
}

pub struct QueryMatcher {
    mode: MatchMode,
    query: String,
    query_chars: Vec<char>,
    case_sensitive: bool,
    /// Fold Unicode variants/diacritics while matching. Applies to fuzzy,
    /// prefix and exact modes only; regex matching always uses raw text.
    normalize: bool,
    regex: Option<regex_lite::Regex>,
    regex_valid: bool,
}

impl QueryMatcher {
    pub fn new(mode: MatchMode, query: &str, case_mode: CaseMode) -> Self {
        Self::new_normalized(mode, query, case_mode, false)
    }

    /// Like [`QueryMatcher::new`], with `-normalize-match` folding enabled when
    /// `normalize` is true.
    pub fn new_normalized(
        mode: MatchMode,
        query: &str,
        case_mode: CaseMode,
        normalize: bool,
    ) -> Self {
        let case_sensitive = match case_mode {
            CaseMode::Smart => query.chars().any(char::is_uppercase),
            CaseMode::Insensitive => false,
            CaseMode::Sensitive => true,
        };
        let query_chars: Vec<char> = if normalize {
            folded_chars(query).map(|(c, _)| c).collect()
        } else {
            query.chars().collect()
        };
        let mut matcher = QueryMatcher {
            mode,
            query: query.to_string(),
            query_chars,
            case_sensitive,
            normalize,
            regex: None,
            regex_valid: true,
        };
        if mode == MatchMode::Regex && !query.is_empty() {
            match RegexBuilder::new(query)
                .case_insensitive(!case_sensitive)
                .build()
            {
                Ok(regex) => matcher.regex = Some(regex),
                Err(_) => matcher.regex_valid = false,
            }
        }
        matcher
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn mode(&self) -> MatchMode {
        self.mode
    }

    pub fn case_sensitive(&self) -> bool {
        self.case_sensitive
    }

    pub fn normalize(&self) -> bool {
        self.normalize
    }

    /// False when the query is an invalid regular expression.
    pub fn is_valid(&self) -> bool {
        self.regex_valid
    }

    pub fn find(&self, haystack: &str) -> Option<MatchResult> {
        if self.query.is_empty() {
            return Some(MatchResult {
                score: 0,
                positions: Vec::new(),
            });
        }
        // A query made entirely of folded-away characters (for example only
        // tashkeel or tatweel) behaves like an empty query. Regex mode is
        // excluded because normalization never applies to regex.
        if self.mode != MatchMode::Regex && self.query_chars.is_empty() {
            return Some(MatchResult {
                score: 0,
                positions: Vec::new(),
            });
        }
        match self.mode {
            MatchMode::Fuzzy => self.find_fuzzy(haystack),
            MatchMode::Prefix => self.find_prefix(haystack),
            MatchMode::Exact => self.find_exact(haystack),
            MatchMode::Regex => self.find_regex(haystack),
        }
    }

    fn find_fuzzy(&self, haystack: &str) -> Option<MatchResult> {
        let hay_len = haystack.chars().count();
        if self.normalize {
            self.fuzzy_scan(folded_chars(haystack), hay_len)
        } else {
            self.fuzzy_scan(
                haystack.chars().enumerate().map(|(i, c)| (c, i as u32)),
                hay_len,
            )
        }
    }

    fn fuzzy_scan<I>(&self, haystack: I, hay_len: usize) -> Option<MatchResult>
    where
        I: Iterator<Item = (char, u32)>,
    {
        let mut qi = 0usize;
        let mut positions = Vec::with_capacity(self.query_chars.len());
        let mut score = 0i32;
        let mut previous_match: Option<usize> = None;
        let mut previous_char: Option<char> = None;
        for (folded_index, (hc, original_index)) in haystack.enumerate() {
            if qi >= self.query_chars.len() {
                break;
            }
            let qc = self.query_chars[qi];
            if chars_equal(hc, qc, self.case_sensitive) {
                positions.push(original_index);
                score += 10;
                let boundary = previous_char.is_none_or(is_boundary);
                if boundary {
                    score += 15;
                }
                if previous_match == Some(folded_index.wrapping_sub(1)) {
                    score += 10;
                }
                if hc == qc {
                    score += 2;
                }
                previous_match = Some(folded_index);
                qi += 1;
            }
            previous_char = Some(hc);
        }

        if qi != self.query_chars.len() {
            return None;
        }
        // Prefer earlier, more compact matches.
        score -= (positions[0] as i32) / 2;
        score -= (hay_len.min(80) as i32) / 5;
        Some(MatchResult { score, positions })
    }

    fn find_prefix(&self, haystack: &str) -> Option<MatchResult> {
        let hay_len = haystack.chars().count();
        if self.normalize {
            self.prefix_scan(folded_chars(haystack), hay_len)
        } else {
            self.prefix_scan(
                haystack.chars().enumerate().map(|(i, c)| (c, i as u32)),
                hay_len,
            )
        }
    }

    fn prefix_scan<I>(&self, mut chars: I, hay_len: usize) -> Option<MatchResult>
    where
        I: Iterator<Item = (char, u32)>,
    {
        let mut positions = Vec::with_capacity(self.query_chars.len());
        for &qc in &self.query_chars {
            let (hc, original_index) = chars.next()?;
            if !chars_equal(hc, qc, self.case_sensitive) {
                return None;
            }
            positions.push(original_index);
        }
        let score = 1000 - (hay_len.min(200) as i32) / 4;
        Some(MatchResult { score, positions })
    }

    fn find_exact(&self, haystack: &str) -> Option<MatchResult> {
        if self.normalize {
            self.exact_scan(folded_chars(haystack))
        } else {
            self.exact_scan(haystack.chars().enumerate().map(|(i, c)| (c, i as u32)))
        }
    }

    fn exact_scan<I>(&self, mut chars: I) -> Option<MatchResult>
    where
        I: Iterator<Item = (char, u32)>,
    {
        let mut positions = Vec::with_capacity(self.query_chars.len());
        for &qc in &self.query_chars {
            let (hc, original_index) = chars.next()?;
            if !chars_equal(hc, qc, self.case_sensitive) {
                return None;
            }
            positions.push(original_index);
        }
        if chars.next().is_some() {
            return None;
        }
        Some(MatchResult {
            score: 2000,
            positions,
        })
    }

    /// Regex matching intentionally ignores `normalize` / `--normalize-match`:
    /// the raw query is compiled and matched against the raw haystack.
    fn find_regex(&self, haystack: &str) -> Option<MatchResult> {
        let regex = self.regex.as_ref()?;
        let m = regex.find(haystack)?;
        let start_char = haystack[..m.start()].chars().count();
        let match_chars = haystack[m.start()..m.end()].chars().count();
        let positions = (start_char..start_char + match_chars)
            .map(|i| i as u32)
            .collect();
        let score = 1500 + (match_chars.min(80) as i32) * 2 - start_char as i32;
        Some(MatchResult { score, positions })
    }
}

/// Map a combi prefix token or `[combi.caps]` key to its origin mode.
/// Case-insensitive; returns None for unknown tokens (callers leave the text literal).
pub fn combi_mode_token(token: &str) -> Option<ModeId> {
    match token.to_ascii_lowercase().as_str() {
        "dr" | "drun" => Some(ModeId::Drun),
        "run" => Some(ModeId::Run),
        "img" | "images" | "wallpaper" => Some(ModeId::Images),
        "win" | "window" => Some(ModeId::Window),
        "ssh" => Some(ModeId::Ssh),
        "files" | "fb" | "filebrowser" => Some(ModeId::Filebrowser),
        _ => None,
    }
}

/// Result of parsing a combi query: `mode` is Some when a valid prefix was
/// consumed, `query` is the remainder matched against entry text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombiQuery {
    pub mode: Option<ModeId>,
    pub query: String,
}

/// Parse an optional combi scope prefix from the raw input query.
///
/// Grammar (frozen): optional leading ASCII spaces, a token of ASCII word
/// characters (`alnum`, `_`, `-`), then either the end of the query or an ASCII
/// space. Only known tokens are prefixes; anything else leaves the whole input
/// literal (so `dr>foo` and `dr\>foo` are literal queries). In the remainder,
/// `\>` unescapes to `>`; no other backslash is special. Leading spaces after
/// the token are stripped.
pub fn parse_combi_query(input: &str) -> CombiQuery {
    let literal = CombiQuery {
        mode: None,
        query: input.to_string(),
    };
    let chars: Vec<(usize, char)> = input.char_indices().collect();
    let mut pos = 0usize;
    while pos < chars.len() && chars[pos].1 == ' ' {
        pos += 1;
    }
    let token_start = pos;
    while pos < chars.len()
        && (chars[pos].1.is_ascii_alphanumeric() || chars[pos].1 == '_' || chars[pos].1 == '-')
    {
        pos += 1;
    }
    if pos == token_start {
        return literal;
    }
    let token: String = chars[token_start..pos].iter().map(|(_, c)| *c).collect();
    if pos < chars.len() && chars[pos].1 != ' ' {
        return literal;
    }
    let Some(mode) = combi_mode_token(&token) else {
        return literal;
    };
    let rest_start = if pos < chars.len() {
        chars[pos].0
    } else {
        input.len()
    };
    let remainder = input[rest_start..].trim_start_matches(' ');
    let mut query = String::with_capacity(remainder.len());
    let mut iter = remainder.chars().peekable();
    while let Some(ch) = iter.next() {
        if ch == '\\' && iter.peek() == Some(&'>') {
            query.push('>');
            iter.next();
        } else {
            query.push(ch);
        }
    }
    CombiQuery {
        mode: Some(mode),
        query,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matches_subsequence_and_highlights() {
        let m = QueryMatcher::new(MatchMode::Fuzzy, "ff", CaseMode::Smart);
        let r = m.find("Firefox").expect("match");
        assert_eq!(r.positions, vec![0, 4]);
        let r = m.find("Fuzzy Finder").expect("match");
        assert_eq!(r.positions, vec![0, 6]);
        assert!(m.find("Safari").is_none());
    }

    #[test]
    fn smart_case_respects_query_uppercase() {
        let lower = QueryMatcher::new(MatchMode::Fuzzy, "fire", CaseMode::Smart);
        assert!(lower.find("Firefox").is_some());
        let upper = QueryMatcher::new(MatchMode::Fuzzy, "FIRE", CaseMode::Smart);
        assert!(upper.find("Firefox").is_none());
        assert!(upper.find("FIREFOX").is_some());
        let insensitive = QueryMatcher::new(MatchMode::Fuzzy, "FIRE", CaseMode::Insensitive);
        assert!(insensitive.find("Firefox").is_some());
    }

    #[test]
    fn prefix_exact_and_regex_modes() {
        let prefix = QueryMatcher::new(MatchMode::Prefix, "fire", CaseMode::Insensitive);
        assert!(prefix.find("Firefox").is_some());
        assert!(prefix.find("Gemini Firefox").is_none());

        let exact = QueryMatcher::new(MatchMode::Exact, "Firefox", CaseMode::Insensitive);
        assert!(exact.find("firefox").is_some());
        assert!(exact.find("Firefox Developer").is_none());

        let regex = QueryMatcher::new(MatchMode::Regex, "^fire.*x$", CaseMode::Insensitive);
        let r = regex.find("Firefox").expect("regex match");
        assert_eq!(r.positions.len(), 7);
        assert!(!QueryMatcher::new(MatchMode::Regex, "[", CaseMode::Smart).is_valid());
    }

    #[test]
    fn unicode_is_handled_by_char_index() {
        let m = QueryMatcher::new(MatchMode::Fuzzy, "cafe", CaseMode::Insensitive);
        assert!(m.find("Cafe").is_some());
        assert!(m.find("Café").is_none());
        let m = QueryMatcher::new(MatchMode::Fuzzy, "caf", CaseMode::Smart);
        assert!(m.find("Café").is_some());
        assert!(m.find("Кафе").is_none());
        let m = QueryMatcher::new(MatchMode::Fuzzy, "ка", CaseMode::Insensitive);
        let r = m.find("Кафе").expect("cyrillic match");
        assert_eq!(r.positions, vec![0, 1]);
    }

    #[test]
    fn empty_query_matches_everything() {
        let m = QueryMatcher::new(MatchMode::Fuzzy, "", CaseMode::Smart);
        let r = m.find("anything").unwrap();
        assert_eq!(r.score, 0);
        assert!(r.positions.is_empty());
    }

    fn normalized(mode: MatchMode, query: &str, case_mode: CaseMode) -> QueryMatcher {
        QueryMatcher::new_normalized(mode, query, case_mode, true)
    }

    #[test]
    fn normalize_arabic_diacritics_match_both_ways() {
        // Query without diacritics matches haystack with tashkeel/shadda.
        let m = normalized(MatchMode::Fuzzy, "محمد", CaseMode::Smart);
        let r = m.find("مُحَمَّد").expect("diacritics folded");
        // Positions are original char indices: م(0), ح(2), م(4), د(7).
        assert_eq!(r.positions, vec![0, 2, 4, 7]);
        // Query with diacritics matches the plain haystack too.
        let m = normalized(MatchMode::Fuzzy, "مُحَمَّد", CaseMode::Smart);
        let r = m.find("محمد").expect("query diacritics folded");
        assert_eq!(r.positions, vec![0, 1, 2, 3]);
        // Prefix and exact work on the folded forms as well.
        let p = normalized(MatchMode::Prefix, "محمد", CaseMode::Smart);
        assert_eq!(p.find("مُحَمَّد").unwrap().positions, vec![0, 2, 4, 7]);
        let e = normalized(MatchMode::Exact, "محمد", CaseMode::Smart);
        assert_eq!(e.find("مُحَمَّد").unwrap().positions, vec![0, 2, 4, 7]);
    }

    #[test]
    fn normalize_arabic_letter_variants() {
        // Alef with hamza/madda/wasla (above/below) folds to plain alef.
        let m = normalized(MatchMode::Fuzzy, "احمد", CaseMode::Smart);
        for hay in ["أحمد", "إحمد", "آحمد", "ٱحمد", "احمد"] {
            let r = m
                .find(hay)
                .unwrap_or_else(|| panic!("expected match for {hay}"));
            // The original alef variant at index 0 is highlighted.
            assert_eq!(r.positions, vec![0, 1, 2, 3], "positions for {hay}");
        }
        // Reverse direction: a query with hamza matches plain alef.
        let m = normalized(MatchMode::Fuzzy, "أحمد", CaseMode::Smart);
        assert_eq!(m.find("احمد").unwrap().positions, vec![0, 1, 2, 3]);

        // Alef maqsura and ya are equivalent.
        let m = normalized(MatchMode::Fuzzy, "مصطفى", CaseMode::Smart);
        assert_eq!(m.find("مصطفي").unwrap().positions, vec![0, 1, 2, 3, 4]);
        let m = normalized(MatchMode::Fuzzy, "مصطفي", CaseMode::Smart);
        assert_eq!(m.find("مصطفى").unwrap().positions, vec![0, 1, 2, 3, 4]);

        // Ta marbuta and ha are equivalent.
        let m = normalized(MatchMode::Fuzzy, "مدرسة", CaseMode::Smart);
        assert_eq!(m.find("مدرسه").unwrap().positions, vec![0, 1, 2, 3, 4]);
        let m = normalized(MatchMode::Fuzzy, "مدرسه", CaseMode::Smart);
        assert_eq!(m.find("مدرسة").unwrap().positions, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn normalize_strips_tatweel_and_keeps_original_positions() {
        // "مـــحمد" has tatweel at char indices 1..=3 (dropped by folding).
        let m = normalized(MatchMode::Fuzzy, "محمد", CaseMode::Smart);
        let r = m.find("مـــحمد").expect("tatweel folded");
        assert_eq!(r.positions, vec![0, 4, 5, 6]);
        // Fuzzy match on a hamza variant highlights the original hamza char.
        let m = normalized(MatchMode::Fuzzy, "احمد", CaseMode::Smart);
        let r = m.find("أحمد").expect("hamza folded");
        assert_eq!(r.positions, vec![0, 1, 2, 3]);
    }

    #[test]
    fn normalize_latin_accents_and_case_modes() {
        let insensitive = |q: &str| normalized(MatchMode::Fuzzy, q, CaseMode::Insensitive);
        assert_eq!(
            insensitive("cafe").find("café").unwrap().positions,
            vec![0, 1, 2, 3]
        );
        assert_eq!(
            insensitive("café").find("cafe").unwrap().positions,
            vec![0, 1, 2, 3]
        );
        assert_eq!(
            insensitive("uber").find("über").unwrap().positions,
            vec![0, 1, 2, 3]
        );
        // Uppercase accents fold to the uppercase base letter when case matters.
        let sensitive = normalized(MatchMode::Fuzzy, "CAFÉ", CaseMode::Sensitive);
        assert!(sensitive.find("cafe").is_none());
        assert!(sensitive.find("CAFE").is_some());
        // Case is preserved under folding: "Café" -> "Cafe" matches "Cafe".
        let smart = normalized(MatchMode::Fuzzy, "Café", CaseMode::Smart);
        assert!(smart.case_sensitive());
        assert_eq!(smart.find("Cafe").unwrap().positions, vec![0, 1, 2, 3]);
        assert!(smart.find("cafe").is_none());
        // Smart case remains insensitive for all-lowercase queries.
        let smart = normalized(MatchMode::Fuzzy, "café", CaseMode::Smart);
        assert!(!smart.case_sensitive());
        assert!(smart.find("CAFE").is_some());
        // Smart case with an uppercase query keeps case strict even though
        // accents fold: "Cafe" does not match lowercase "café".
        let smart = normalized(MatchMode::Fuzzy, "Cafe", CaseMode::Smart);
        assert!(smart.case_sensitive());
        assert!(smart.find("café").is_none());
        assert!(smart.find("Café").is_some());
        // 2-char folds: ß -> ss, æ -> ae, œ -> oe.
        let m = normalized(MatchMode::Fuzzy, "strasse", CaseMode::Insensitive);
        assert_eq!(
            m.find("Straße").unwrap().positions,
            vec![0, 1, 2, 3, 4, 4, 5]
        );
        let m = normalized(MatchMode::Fuzzy, "ae", CaseMode::Insensitive);
        assert_eq!(m.find("æ").unwrap().positions, vec![0, 0]);
        let m = normalized(MatchMode::Fuzzy, "oe", CaseMode::Insensitive);
        assert_eq!(m.find("œ").unwrap().positions, vec![0, 0]);
    }

    #[test]
    fn normalize_prefix_and_exact_modes_report_original_positions() {
        let p = normalized(MatchMode::Prefix, "cafe", CaseMode::Insensitive);
        assert_eq!(p.find("café noir").unwrap().positions, vec![0, 1, 2, 3]);
        assert!(p.find("le café").is_none());
        let e = normalized(MatchMode::Exact, "cafe", CaseMode::Insensitive);
        assert_eq!(e.find("café").unwrap().positions, vec![0, 1, 2, 3]);
        assert!(e.find("café noir").is_none());
        // Exact with a dropped mark (tashkeel) matches the plain word.
        let e = normalized(MatchMode::Exact, "محمد", CaseMode::Smart);
        assert_eq!(e.find("مُحَمَّد").unwrap().positions, vec![0, 2, 4, 7]);
    }

    #[test]
    fn normalization_off_keeps_existing_behavior() {
        let m =
            QueryMatcher::new_normalized(MatchMode::Fuzzy, "cafe", CaseMode::Insensitive, false);
        assert!(m.find("café").is_none());
        // Without normalization, "Café" query folds nothing and only matches
        // an exact accented haystack (case-insensitively).
        let m =
            QueryMatcher::new_normalized(MatchMode::Fuzzy, "café", CaseMode::Insensitive, false);
        assert!(m.find("cafe").is_none());
        let m = QueryMatcher::new_normalized(MatchMode::Fuzzy, "مصطفى", CaseMode::Smart, false);
        assert!(m.find("مصطفي").is_none());
        // Without folding ta marbuta/ha and alef/ya stay distinct.
        let m = QueryMatcher::new_normalized(MatchMode::Fuzzy, "مدرسة", CaseMode::Smart, false);
        assert!(m.find("مدرسه").is_none());
        // `new` is equivalent to normalize = false.
        let m = QueryMatcher::new(MatchMode::Fuzzy, "cafe", CaseMode::Insensitive);
        assert!(!m.normalize());
        assert!(m.find("café").is_none());
    }

    #[test]
    fn normalize_does_not_apply_to_regex() {
        let m = normalized(MatchMode::Regex, "cafe", CaseMode::Insensitive);
        assert!(m.find("café").is_none());
        assert!(m.find("cafe").is_some());
        let m = normalized(MatchMode::Regex, "محمد", CaseMode::Smart);
        assert!(m.find("مُحَمَّد").is_none());
        assert!(m.find("محمد").is_some());
        // A regex for the folded spelling does not match accented input either
        // (while "." would match the single char é, the literal "e" does not).
        let m = normalized(MatchMode::Regex, "^cafe$", CaseMode::Insensitive);
        assert!(m.find("café").is_none());
        assert!(m.find("cafe").is_some());
    }

    #[test]
    fn normalize_query_of_only_dropped_characters_matches_like_empty() {
        let m = normalized(MatchMode::Fuzzy, "\u{064B}\u{0640}", CaseMode::Smart);
        let r = m.find("anything").expect("empty folded query matches");
        assert_eq!(r.score, 0);
        assert!(r.positions.is_empty());
    }

    #[test]
    fn normalize_drops_zero_width_and_bidi_marks() {
        let m = normalized(MatchMode::Exact, "abc", CaseMode::Insensitive);
        assert_eq!(
            m.find("a\u{200B}b\u{202E}c").unwrap().positions,
            vec![0, 2, 4]
        );
    }

    #[test]
    fn combi_mode_token_table() {
        for (token, mode) in [
            ("dr", Some(ModeId::Drun)),
            ("drun", Some(ModeId::Drun)),
            ("DR", Some(ModeId::Drun)),
            ("Drun", Some(ModeId::Drun)),
            ("run", Some(ModeId::Run)),
            ("RUN", Some(ModeId::Run)),
            ("img", Some(ModeId::Images)),
            ("images", Some(ModeId::Images)),
            ("wallpaper", Some(ModeId::Images)),
            ("win", Some(ModeId::Window)),
            ("window", Some(ModeId::Window)),
            ("ssh", Some(ModeId::Ssh)),
            ("files", Some(ModeId::Filebrowser)),
            ("fb", Some(ModeId::Filebrowser)),
            ("filebrowser", Some(ModeId::Filebrowser)),
            ("", None),
            ("zz", None),
            ("drun2", None),
            ("combi", None),
            ("dmenu", None),
            ("script", None),
            ("history", None),
        ] {
            assert_eq!(combi_mode_token(token), mode, "token {token:?}");
        }
    }

    #[test]
    fn combi_prefix_parse_table() {
        let cases: &[(&str, Option<ModeId>, &str)] = &[
            ("dr foo", Some(ModeId::Drun), "foo"),
            ("  DR   foo", Some(ModeId::Drun), "foo"),
            ("drun", Some(ModeId::Drun), ""),
            ("drun ", Some(ModeId::Drun), ""),
            ("run true", Some(ModeId::Run), "true"),
            ("img x", Some(ModeId::Images), "x"),
            ("images x", Some(ModeId::Images), "x"),
            ("wallpaper x", Some(ModeId::Images), "x"),
            ("win x", Some(ModeId::Window), "x"),
            ("window x", Some(ModeId::Window), "x"),
            ("ssh beta", Some(ModeId::Ssh), "beta"),
            ("files x", Some(ModeId::Filebrowser), "x"),
            ("fb x", Some(ModeId::Filebrowser), "x"),
            ("filebrowser x", Some(ModeId::Filebrowser), "x"),
            ("dr>foo", None, "dr>foo"),
            ("dr\\>foo", None, "dr\\>foo"),
            ("dr >foo", Some(ModeId::Drun), ">foo"),
            ("dr \\>foo", Some(ModeId::Drun), ">foo"),
            ("dr \\>", Some(ModeId::Drun), ">"),
            ("dr \\\\>x", Some(ModeId::Drun), "\\>x"),
            ("zz foo", None, "zz foo"),
            ("foo", None, "foo"),
            ("", None, ""),
            ("   ", None, "   "),
            ("dr-foo x", None, "dr-foo x"),
            ("dr:foo", None, "dr:foo"),
            ("dr:foo", None, "dr:foo"),
            ("dr :foo", Some(ModeId::Drun), ":foo"),
            ("\\>foo", None, "\\>foo"),
            ("  dr  >x", Some(ModeId::Drun), ">x"),
            ("dr\tx", None, "dr\tx"),
        ];
        for (input, mode, query) in cases {
            assert_eq!(
                parse_combi_query(input),
                CombiQuery {
                    mode: *mode,
                    query: query.to_string(),
                },
                "input {input:?}"
            );
        }
    }
}
