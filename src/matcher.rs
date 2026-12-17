//! Fuzzy/prefix/exact/regex matching with highlight positions.

use regex_lite::RegexBuilder;
use serde::Deserialize;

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

pub struct QueryMatcher {
    mode: MatchMode,
    query: String,
    query_chars: Vec<char>,
    case_sensitive: bool,
    regex: Option<regex_lite::Regex>,
    regex_valid: bool,
}

impl QueryMatcher {
    pub fn new(mode: MatchMode, query: &str, case_mode: CaseMode) -> Self {
        let case_sensitive = match case_mode {
            CaseMode::Smart => query.chars().any(char::is_uppercase),
            CaseMode::Insensitive => false,
            CaseMode::Sensitive => true,
        };
        let mut matcher = QueryMatcher {
            mode,
            query: query.to_string(),
            query_chars: query.chars().collect(),
            case_sensitive,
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
        match self.mode {
            MatchMode::Fuzzy => self.find_fuzzy(haystack),
            MatchMode::Prefix => self.find_prefix(haystack),
            MatchMode::Exact => self.find_exact(haystack),
            MatchMode::Regex => self.find_regex(haystack),
        }
    }

    fn find_fuzzy(&self, haystack: &str) -> Option<MatchResult> {
        let hay: Vec<char> = haystack.chars().collect();
        let mut qi = 0usize;
        let mut positions = Vec::with_capacity(self.query_chars.len());
        let mut score = 0i32;
        let mut previous_match: Option<usize> = None;

        for (hi, &hc) in hay.iter().enumerate() {
            if qi >= self.query_chars.len() {
                break;
            }
            let qc = self.query_chars[qi];
            if chars_equal(hc, qc, self.case_sensitive) {
                positions.push(hi as u32);
                score += 10;
                let boundary = hi == 0 || is_boundary(hay[hi - 1]);
                if boundary {
                    score += 15;
                }
                if previous_match == Some(hi.wrapping_sub(1)) {
                    score += 10;
                }
                if hc == qc {
                    score += 2;
                }
                previous_match = Some(hi);
                qi += 1;
            }
        }

        if qi != self.query_chars.len() {
            return None;
        }
        // Prefer earlier, more compact matches.
        score -= (positions[0] as i32) / 2;
        score -= (hay.len().min(80) as i32) / 5;
        Some(MatchResult { score, positions })
    }

    fn find_prefix(&self, haystack: &str) -> Option<MatchResult> {
        let hay: Vec<char> = haystack.chars().collect();
        if hay.len() < self.query_chars.len() {
            return None;
        }
        for (i, &qc) in self.query_chars.iter().enumerate() {
            if !chars_equal(hay[i], qc, self.case_sensitive) {
                return None;
            }
        }
        let positions = (0..self.query_chars.len() as u32).collect();
        let score = 1000 - (hay.len().min(200) as i32) / 4;
        Some(MatchResult { score, positions })
    }

    fn find_exact(&self, haystack: &str) -> Option<MatchResult> {
        let hay: Vec<char> = haystack.chars().collect();
        if hay.len() != self.query_chars.len() {
            return None;
        }
        for (hc, qc) in hay.iter().zip(self.query_chars.iter()) {
            if !chars_equal(*hc, *qc, self.case_sensitive) {
                return None;
            }
        }
        Some(MatchResult {
            score: 2000,
            positions: (0..hay.len() as u32).collect(),
        })
    }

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
}
