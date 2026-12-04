//! Plain-code checks on what the model says (ADR-009 grounding). The model proposes; this module
//! decides what the user gets to see. Nothing here trusts the model's own claims.
use crate::view::Line;
use std::collections::{BTreeSet, HashMap};

/// Line ids written as `[L12]`, `[L12, L15]`, `[L12][L15]` or a bare `L12`, in order, no repeats.
pub fn parse_citations(text: &str) -> Vec<u64> {
    let bytes: Vec<char> = text.chars().collect();
    let mut out: Vec<u64> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        // A bracket of numbers, with or without the L: [L12], [12], [6, 7, 8].
        if c == '[' {
            if let Some(close) = bytes[i + 1..].iter().position(|&b| b == ']') {
                let inner: String = bytes[i + 1..i + 1 + close].iter().collect();
                let parts: Vec<&str> = inner
                    .split(|ch: char| ch == ',' || ch.is_whitespace())
                    .filter(|p| !p.is_empty())
                    .collect();
                let nums: Vec<u64> = parts
                    .iter()
                    .filter_map(|p| p.trim_start_matches(['L', 'l']).parse::<u64>().ok())
                    .collect();
                if !parts.is_empty() && nums.len() == parts.len() {
                    for id in nums {
                        if !out.contains(&id) {
                            out.push(id);
                        }
                    }
                    i += close + 2;
                    continue;
                }
            }
        }
        let boundary = i == 0 || !bytes[i - 1].is_alphanumeric();
        if (c == 'L' || c == 'l') && boundary {
            let mut j = i + 1;
            let mut n = String::new();
            while j < bytes.len() && bytes[j].is_ascii_digit() && n.len() < 9 {
                n.push(bytes[j]);
                j += 1;
            }
            let ends_clean = j >= bytes.len() || !bytes[j].is_alphanumeric();
            if !n.is_empty() && ends_clean {
                if let Ok(id) = n.parse::<u64>() {
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Removes citation marks like `[L12]`, `[L12, L15]`, or bare `L12` from visible text.
pub fn strip_citations(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        match after.find(']') {
            Some(close) => {
                let inner = &after[..close];
                let is_cite = !inner.is_empty()
                    && inner
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|p| !p.is_empty())
                        .all(|p| {
                            let p = p.trim_start_matches(['L', 'l']);
                            !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())
                        });
                out.push_str(&rest[..open]);
                if !is_cite {
                    out.push_str(&rest[open..open + 1 + close + 1]);
                }
                rest = &rest[open + 1 + close + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    // Also remove bare `L12` citations (matching `parse_citations`).
    let chars: Vec<char> = out.chars().collect();
    let mut clean = String::with_capacity(out.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let boundary = i == 0 || !chars[i - 1].is_alphanumeric();
        if (c == 'L' || c == 'l') && boundary {
            let mut j = i + 1;
            let mut digits = 0usize;
            while j < chars.len() && chars[j].is_ascii_digit() && digits < 9 {
                j += 1;
                digits += 1;
            }
            let ends_clean = j >= chars.len() || !chars[j].is_alphanumeric();
            if digits > 0 && ends_clean {
                i = j;
                continue;
            }
        }
        clean.push(c);
        i += 1;
    }
    let joined = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    // Removing a mark in front of punctuation must not leave a gap ("Thursday .").
    joined
        .replace(" .", ".")
        .replace(" ,", ",")
        .replace(" ;", ";")
}

const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
/// Capitalized words that are not names.
const NOT_NAMES: [&str; 22] = [
    "i", "the", "a", "an", "we", "you", "he", "she", "they", "it", "this", "that", "me", "others",
    "action", "owner", "due", "not", "stated", "unknown", "yes", "no",
];

fn normalize_word(raw: &str) -> String {
    let w = raw
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '\u{2019}')
        .to_lowercase();
    let w = w
        .strip_suffix("'s")
        .or_else(|| w.strip_suffix("\u{2019}s"))
        .unwrap_or(&w);
    w.trim_matches(['\'', '\u{2019}']).to_string()
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '\u{2019}')
        .map(normalize_word)
        .filter(|w| !w.is_empty())
        .collect()
}

/// Normalize one numeric token (optional leading `-`, digits with optional `.fraction`).
/// Preserves zero (`"0"`), decimals (`"0.5"`), and signs (`"-5"`).
fn normalize_number(raw: &str) -> String {
    let (neg, body) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let (int_part, frac_part) = match body.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (body, None),
    };
    let int_clean = int_part.trim_start_matches('0');
    let int_str = if int_clean.is_empty() { "0" } else { int_clean };
    let frac_clean = frac_part
        .map(|f| f.trim_end_matches('0'))
        .filter(|f| !f.is_empty());
    let mut out = String::new();
    if neg && (int_str != "0" || frac_clean.is_some()) {
        out.push('-');
    }
    out.push_str(int_str);
    if let Some(f) = frac_clean {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// Extract normalized numbers from text: collapses thousands separators (`5,000` -> `5000`),
/// preserves zeros (`0`), decimals (`0.5`), and negative signs (`-5`), while splitting times
/// like `10:30` into `10` and `30`.
fn extract_numbers(text: &str) -> BTreeSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i < chars.len() {
        let neg = chars[i] == '-'
            && (i == 0 || !chars[i - 1].is_alphanumeric())
            && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if chars[i].is_ascii_digit() || neg {
            let mut tok = String::new();
            if neg {
                tok.push('-');
                i += 1;
            }
            let mut seen_dot = false;
            while i < chars.len() {
                let c = chars[i];
                if c.is_ascii_digit() {
                    tok.push(c);
                    i += 1;
                } else if c == ','
                    && !seen_dot
                    && chars.get(i + 1).is_some_and(char::is_ascii_digit)
                {
                    // Thousands separator inside a number (`5,000` -> `5000`).
                    i += 1;
                } else if c == '.'
                    && !seen_dot
                    && chars.get(i + 1).is_some_and(char::is_ascii_digit)
                {
                    seen_dot = true;
                    tok.push('.');
                    i += 1;
                } else {
                    break;
                }
            }
            out.insert(normalize_number(&tok));
        } else {
            i += 1;
        }
    }
    out
}

fn is_numeric_fact(fact: &str) -> bool {
    let body = fact.strip_prefix('-').unwrap_or(fact);
    !body.is_empty()
        && body.chars().any(|c| c.is_ascii_digit())
        && body.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// A capitalized word at the start of a sentence is only checked as a name when a verb that
/// people do (will, asked, needs...) follows it: "Marcus asked" names an actor, "Budget review"
/// does not. Keeps real summaries from being dropped for starting with an ordinary word.
const ACTOR_VERBS: [&str; 24] = [
    "will",
    "would",
    "asked",
    "said",
    "says",
    "needs",
    "need",
    "wants",
    "want",
    "can",
    "could",
    "should",
    "must",
    "is",
    "was",
    "has",
    "agreed",
    "confirmed",
    "owns",
    "to",
    "promised",
    "suggested",
    "mentioned",
    "noted",
];

/// Things a claim asserts that the source must also contain: numbers, weekdays, months, and
/// capitalized words that look like names.
pub fn checkable_facts(claim: &str) -> BTreeSet<String> {
    let tokens: Vec<&str> = claim.split_whitespace().collect();
    let clean = |raw: &str| -> String {
        raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '\u{2019}')
            .to_string()
    };
    let mut facts = BTreeSet::new();
    let mut sentence_start = true;
    for (i, raw) in tokens.iter().enumerate() {
        let word = clean(raw);
        let ends_sentence = raw.ends_with(['.', '!', '?', ':']);
        if word.is_empty() {
            sentence_start = ends_sentence || sentence_start;
            continue;
        }
        if word.chars().any(|c| c.is_ascii_digit()) {
            facts.extend(extract_numbers(raw));
        } else {
            let lower = normalize_word(&word);
            if WEEKDAYS.contains(&lower.as_str()) || MONTHS.contains(&lower.as_str()) {
                facts.insert(lower);
            } else if word.chars().next().is_some_and(char::is_uppercase)
                && !NOT_NAMES.contains(&lower.as_str())
                && lower.chars().count() > 1
            {
                let next = tokens.get(i + 1).map(|t| normalize_word(&clean(t)));
                let actor = next.is_some_and(|n| ACTOR_VERBS.contains(&n.as_str()));
                if !sentence_start || actor {
                    for part in word.split('-') {
                        let p = normalize_word(part);
                        if p.chars().count() > 1 && !NOT_NAMES.contains(&p.as_str()) {
                            facts.insert(p);
                        }
                    }
                }
            }
        }
        sentence_start = ends_sentence;
    }
    facts.remove("");
    facts
}

/// Plain rejection kind (never carries transcript or claim text; CLAUDE.md rule 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    NoCitation,
    UnknownLine,
    UnsupportedFact,
}

/// Looks lines up by id.
pub struct Evidence<'a> {
    by_id: HashMap<u64, &'a Line>,
    /// Names that may appear without being in a cited line (the Participants section).
    pub participants: Vec<String>,
}

impl<'a> Evidence<'a> {
    pub fn new(lines: &'a [Line], participants: &[String]) -> Self {
        Self {
            by_id: lines.iter().map(|l| (l.id, l)).collect(),
            participants: participants.iter().map(|p| p.to_lowercase()).collect(),
        }
    }

    /// True if at least one cited line was spoken by `speaker`.
    pub fn has_speaker(&self, cited: &[u64], speaker: &str) -> bool {
        cited.iter().any(|id| {
            self.by_id
                .get(id)
                .is_some_and(|l| l.speaker.eq_ignore_ascii_case(speaker))
        })
    }

    /// True if every word in `name` is supported by the cited lines or the participant list.
    pub fn name_supported(&self, name: &str, cited: &[u64]) -> bool {
        let mut source = String::new();
        for id in cited {
            if let Some(l) = self.by_id.get(id) {
                source.push(' ');
                source.push_str(&l.text);
                source.push(' ');
                source.push_str(&l.speaker);
            }
        }
        let source_words: BTreeSet<String> = words(&source).into_iter().collect();
        let participant_words: BTreeSet<String> =
            self.participants.iter().flat_map(|p| words(p)).collect();
        let name_words = words(name);
        !name_words.is_empty()
            && name_words
                .iter()
                .all(|w| source_words.contains(w) || participant_words.contains(w))
    }

    /// `provided` is the set of ids the model was shown: citing anything else is rejected.
    pub fn check(&self, claim: &str, cited: &[u64], provided: &[u64]) -> Result<(), Reject> {
        if cited.is_empty() {
            return Err(Reject::NoCitation);
        }
        let mut source = String::new();
        for id in cited {
            if !provided.contains(id) {
                return Err(Reject::UnknownLine);
            }
            let Some(l) = self.by_id.get(id) else {
                return Err(Reject::UnknownLine);
            };
            source.push(' ');
            source.push_str(&l.text);
            source.push(' ');
            source.push_str(&l.speaker);
        }
        let source_words: BTreeSet<String> = words(&source).into_iter().collect();
        let source_numbers = extract_numbers(&source);
        let participant_words: BTreeSet<String> =
            self.participants.iter().flat_map(|p| words(p)).collect();
        for fact in checkable_facts(&strip_citations(claim)) {
            let found = if is_numeric_fact(&fact) {
                source_numbers.contains(&fact) || number_word_matches(&fact, &source_words)
            } else {
                let singular = fact.strip_suffix('s').unwrap_or(&fact).to_string();
                let plural = format!("{fact}s");
                source_words.contains(&fact)
                    || source_words.contains(&singular)
                    || source_words.contains(&plural)
                    || participant_words.contains(&fact)
            };
            if !found {
                return Err(Reject::UnsupportedFact);
            }
        }
        Ok(())
    }
}

/// "fifteenth" in the source supports "15" in the claim, and so on for small numbers.
fn number_word_matches(n: &str, source: &BTreeSet<String>) -> bool {
    const WORDS: [(&str, &[&str]); 13] = [
        ("0", &["zero"]),
        ("1", &["one", "first"]),
        ("2", &["two", "second"]),
        ("3", &["three", "third"]),
        ("4", &["four", "fourth"]),
        ("5", &["five", "fifth"]),
        ("6", &["six", "sixth"]),
        ("7", &["seven", "seventh"]),
        ("8", &["eight", "eighth"]),
        ("9", &["nine", "ninth"]),
        ("10", &["ten", "tenth"]),
        ("15", &["fifteen", "fifteenth"]),
        ("30", &["thirty", "thirtieth"]),
    ];
    WORDS
        .iter()
        .find(|(d, _)| *d == n)
        .is_some_and(|(_, ws)| ws.iter().any(|w| source.contains(*w)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn bare_numbers_in_brackets_and_tidy_punctuation() {
        assert_eq!(parse_citations("Done. [10]"), vec![10]);
        assert_eq!(parse_citations("Done [6, 7, 8]."), vec![6, 7, 8]);
        assert_eq!(parse_citations("Items [1,2] and [L3]"), vec![1, 2, 3]);
        assert!(parse_citations("a [note] and [2024 plan]").is_empty());
        assert_eq!(strip_citations("Due Thursday [L2]."), "Due Thursday.");
        assert_eq!(strip_citations("Due Thursday L2."), "Due Thursday.");
    }

    use super::*;

    fn lines() -> Vec<Line> {
        let mk = |id, who: &str, text: &str| Line {
            id,
            t_ms: id * 10_000,
            speaker: who.into(),
            text: text.into(),
        };
        vec![
            mk(1, "Others", "Finance needs the numbers by Friday."),
            mk(2, "Me", "I will send them to Dana on the fifteenth."),
            mk(3, "Others", "The vendor call is at 10:30 on Tuesday."),
            mk(4, "Others", "Let's talk about lunch."),
            mk(5, "Others", "The quote is 5 dollars and 0.5 mg dose."),
        ]
    }

    #[test]
    fn citations_parse_in_several_shapes() {
        assert_eq!(parse_citations("Done [L12]."), vec![12]);
        assert_eq!(parse_citations("[L3, L7] and L9, [L3]"), vec![3, 7, 9]);
        assert_eq!(
            parse_citations("no ids here, Lola 5, ALL1"),
            Vec::<u64>::new()
        );
        assert_eq!(parse_citations("[l4]"), vec![4]);
    }

    #[test]
    fn citation_marks_are_stripped_but_other_brackets_stay() {
        assert_eq!(
            strip_citations("Send it [L2] today [L3, L4]."),
            "Send it today."
        );
        assert_eq!(strip_citations("Use [the form] [L1]"), "Use [the form]");
    }

    #[test]
    fn facts_are_numbers_days_months_and_midsentence_names() {
        let f = checkable_facts("Dana will send the numbers by Friday 15 June to Acme.");
        for want in ["dana", "friday", "15", "june", "acme"] {
            assert!(f.contains(want), "missing {want}: {f:?}");
        }
        // An ordinary first word is not a name; one that acts like a person is checked.
        assert!(!checkable_facts("Budget review is ready.").contains("budget"));
        assert!(checkable_facts("Marcus asked about it.").contains("marcus"));
    }

    #[test]
    fn zeros_thousands_decimals_and_signs_are_verified_exactly() {
        let l = lines();
        let e = Evidence::new(&l, &[]);
        let provided = [1, 2, 3, 4, 5];
        assert_eq!(
            e.check("The quote is 5 dollars and 0.5 mg", &[5], &provided),
            Ok(())
        );
        // Hallucinated zero, thousands separator, wrong decimal, or negated sign must fail.
        assert_eq!(
            e.check("The quote is 0 dollars", &[5], &provided),
            Err(Reject::UnsupportedFact)
        );
        assert_eq!(
            e.check("The quote is 5,000 dollars", &[5], &provided),
            Err(Reject::UnsupportedFact)
        );
        assert_eq!(
            e.check("The dose is 50 mg", &[5], &provided),
            Err(Reject::UnsupportedFact)
        );
        assert_eq!(
            e.check("The change is -5 dollars", &[5], &provided),
            Err(Reject::UnsupportedFact)
        );
    }

    #[test]
    fn supported_claims_pass_and_unsupported_facts_fail() {
        let l = lines();
        let e = Evidence::new(&l, &["Dana Sample".to_string()]);
        let provided = [1, 2, 3, 4];
        assert_eq!(e.check("Numbers are due Friday", &[1], &provided), Ok(()));
        // "Dana" is in the cited line and the fifteenth supports 15.
        assert_eq!(e.check("Send to Dana by the 15th", &[2], &provided), Ok(()));
        assert_eq!(
            e.check("Dana's report is due on the 15th", &[2], &provided),
            Ok(())
        );
        assert_eq!(
            e.check("Numbers are due Thursday", &[1], &provided),
            Err(Reject::UnsupportedFact)
        );
        assert_eq!(
            e.check("The call is at 10:45", &[3], &provided),
            Err(Reject::UnsupportedFact)
        );
        assert_eq!(
            e.check("The call is at 10:30 Tuesday", &[3], &provided),
            Ok(())
        );
    }

    #[test]
    fn names_may_come_from_participants_and_unknown_names_fail() {
        let l = lines();
        let e = Evidence::new(&l, &["Priya Sample".to_string()]);
        let provided = [1, 2, 3, 4];
        assert_eq!(
            e.check("Priya asked for the numbers", &[1], &provided),
            Ok(())
        );
        assert_eq!(
            e.check("Marcus asked for the numbers", &[1], &provided),
            Err(Reject::UnsupportedFact)
        );
    }

    #[test]
    fn missing_or_foreign_citations_are_rejected() {
        let l = lines();
        let e = Evidence::new(&l, &[]);
        assert_eq!(e.check("Anything", &[], &[1]), Err(Reject::NoCitation));
        assert_eq!(e.check("Anything", &[2], &[1]), Err(Reject::UnknownLine));
        assert_eq!(e.check("Anything", &[99], &[99]), Err(Reject::UnknownLine));
    }
}
