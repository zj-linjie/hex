//! What to learn from a correction: after Hex pastes a dictation, the field
//! can be read once more when the watch ends and compared with the text it
//! held right after the paste. A replacement inside the pasted text that
//! turns into a name-like word can suggest a spelling for review.
//! Everything here is pure: no
//! settings store, no Accessibility, no clock.

use std::ops::Range;

use crate::dictation::vocabulary::{MAX_TERM_CHARS, VocabularyEntry, same};

/// Most terms one corrected paste teaches.
const MAX_LEARNED: usize = 5;
/// Longest field, in words, an edit is read from. Longer fields are not
/// diffed at all.
const MAX_WORDS: usize = 400;
/// Most consecutive name-like words one phrase term keeps.
const MAX_PHRASE_WORDS: usize = 3;
/// The share of the inserted words an edit may replace or delete before it
/// reads as a rewrite rather than a correction, once more than
/// [`MIN_CHANGED`] of them changed.
const MAX_CHANGED_PERCENT: usize = 60;
/// Most inserted words an edit may replace or delete however short the
/// paste: fixing a two- or three-word dictation usually rewrites all of it.
const MIN_CHANGED: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Correction {
    pub term: String,
    pub alias: String,
}

/// Align the last pasted span against the edited field. Han characters
/// form individual diff units so adjacent prose cannot become part of a
/// product name. Only a bounded replacement can supply a spelling pair.
pub(crate) fn learned_terms(
    baseline: &str,
    inserted: &str,
    edited: &str,
    known: &[VocabularyEntry],
) -> Vec<Correction> {
    if edited == baseline {
        return Vec::new();
    }
    let inserted = inserted.trim();
    if inserted.is_empty() {
        return Vec::new();
    }
    let Some(start) = last_whole_word(baseline, inserted) else {
        return Vec::new();
    };
    let baseline_tokens = tokenize(baseline);
    let edited_tokens = tokenize(edited);
    if baseline_tokens.len() > MAX_WORDS || edited_tokens.len() > MAX_WORDS {
        return Vec::new();
    }
    let Some(inserted_span) = span(&baseline_tokens, start, start + inserted.len()) else {
        return Vec::new();
    };
    let hunks = hunks(&baseline_tokens, &edited_tokens);
    let changed: usize = hunks
        .iter()
        .filter(|hunk| contained(&hunk.removed, &inserted_span))
        .map(|hunk| hunk.removed.len())
        .sum();
    let allowed = (inserted_span.len() * MAX_CHANGED_PERCENT / 100).max(MIN_CHANGED);
    // A short phonetic spelling can be four to six Han characters
    // even when it represents a single product name.
    let short_han_pair = hunks.len() == 1
        && changed <= 6
        && hunks[0].added.len() == 1
        && baseline_tokens[hunks[0].removed.clone()]
            .iter()
            .all(|t| t.word.starts_with(han))
        && name_like(&edited_tokens[hunks[0].added.start]);
    if changed > allowed && !short_han_pair {
        return Vec::new();
    }
    let mut terms = Vec::new();
    for hunk in &hunks {
        if hunk.removed.is_empty()
            || hunk.added.is_empty()
            || !contained(&hunk.removed, &inserted_span)
        {
            continue;
        }
        let removed = &baseline_tokens[hunk.removed.clone()];
        let added = &edited_tokens[hunk.added.clone()];
        let before = &baseline[removed[0].start..removed.last().unwrap().end];
        let after = &edited[added[0].start..added.last().unwrap().end];
        if removed[0].start
            + before
                .trim_end_matches(|c: char| !c.is_alphanumeric())
                .len()
            > start + inserted.len()
            || added
                .iter()
                .skip(1)
                .chain(removed.iter().skip(1))
                .any(|t| t.sentence_start)
            || address(baseline, removed[0].start)
            || address(edited, added[0].start)
            || [before, after]
                .iter()
                .any(|part| part.contains(['/', '\\', '@', ':', '?', '#', '=']))
        {
            continue;
        }
        let (term, mut alias) = if added.len() <= MAX_PHRASE_WORDS && added.iter().all(name_like) {
            (
                strip_punctuation(after).to_owned(),
                strip_punctuation(before).to_owned(),
            )
        } else if let Some(pair) = bounded_han_name(
            baseline,
            edited,
            removed,
            added,
            start..start + inserted.len(),
        ) {
            pair
        } else {
            continue;
        };
        if !safe_pair(&term, &alias) {
            continue;
        }
        if same(&term, &alias) {
            alias.clear();
        }
        let correction = Correction { term, alias };
        if known.iter().any(|entry| {
            entry.sounds_like.iter().any(|s| same(s, &correction.term))
                || (same(&entry.term, &correction.term)
                    && (correction.alias.is_empty()
                        || entry.sounds_like.iter().any(|s| same(s, &correction.alias))))
        }) || terms.contains(&correction)
        {
            continue;
        }
        terms.push(correction);
        if terms.len() == MAX_LEARNED {
            break;
        }
    }
    terms
}

/// One field token, with independent boundaries for Han characters.
struct Token<'a> {
    /// The token without its leading and trailing punctuation, compared and
    /// learned as is. Empty for a punctuation-only token.
    word: &'a str,
    /// Byte offsets of the whole token in its field.
    start: usize,
    end: usize,
    /// Whether the token opens a sentence: the field's first token, one
    /// after a line break, or one after a token ending in a colon, period,
    /// exclamation mark, or question mark. A capitalized word there is
    /// ordinary, so it is not name-like.
    sentence_start: bool,
}

/// One gap between two matched words of the word diff.
struct Hunk {
    removed: Range<usize>,
    added: Range<usize>,
}

fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (index, character) in text.char_indices() {
        if character.is_whitespace()
            || han(character)
            || "，。！？：；、（）《》".contains(character)
        {
            if let Some(start) = start.take() {
                push_token(&mut tokens, text, start, index);
            }
            if !character.is_whitespace() {
                push_token(&mut tokens, text, index, index + character.len_utf8());
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(start) = start {
        push_token(&mut tokens, text, start, text.len());
    }
    tokens
}

fn push_token<'a>(tokens: &mut Vec<Token<'a>>, text: &'a str, start: usize, end: usize) {
    let sentence_start = tokens.last().is_none_or(|previous| {
        breaks_line(&text[previous.end..start])
            || ends_sentence(&text[previous.start..previous.end])
    });
    tokens.push(Token {
        word: strip_punctuation(&text[start..end]),
        start,
        end,
        sentence_start,
    });
}

/// Whether the whitespace between two tokens opens a new line, so the next
/// token is a sentence start. A carriage return and a Unicode line or
/// paragraph separator open one as a newline does.
fn breaks_line(gap: &str) -> bool {
    gap.chars()
        .any(|character| matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
}

/// Whether a token's end closes its sentence: a colon always opens a new
/// one, and a period, exclamation mark, or question mark does once trailing
/// closing quotes and brackets are ignored, so "go." ends a sentence.
fn ends_sentence(token: &str) -> bool {
    token
        .trim_end_matches(['"', '\'', '”', '’', ')', ']'])
        .ends_with([':', '.', '!', '?'])
}

/// The last byte offset of `needle` in `haystack` that keeps the word
/// boundary each of its edges asks for: an alphanumeric edge must not touch
/// another alphanumeric character (or only the field's edge), while a
/// punctuation edge, such as a paste that began at a comma, may sit against
/// one. A later occurrence inside a longer word ("ok" in "book") is skipped
/// for the pasted one before it.
pub(crate) fn last_whole_word(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let punctuated = |character: char| !character.is_alphanumeric() || han(character);
    let left_free = needle.chars().next().is_some_and(punctuated);
    let right_free = needle.chars().next_back().is_some_and(punctuated);
    let mut end = haystack.len();
    loop {
        let index = haystack[..end].rfind(needle)?;
        let before = haystack[..index].chars().next_back();
        let after = haystack[index + needle.len()..].chars().next();
        let left = left_free || before.is_none_or(punctuated);
        let right = right_free || after.is_none_or(punctuated);
        if left && right {
            return Some(index);
        }
        // Search strictly before this occurrence. `index` is a character
        // boundary because it begins a match.
        if index == 0 {
            return None;
        }
        end = index;
    }
}

/// A token between its first and last alphanumeric character, so internal
/// apostrophes, hyphens, and dots stay.
fn strip_punctuation(token: &str) -> &str {
    let Some(start) = token
        .char_indices()
        .find(|(_, character)| character.is_alphanumeric())
        .map(|(index, _)| index)
    else {
        return "";
    };
    let end = token
        .char_indices()
        .rev()
        .find(|(_, character)| character.is_alphanumeric())
        .map_or(token.len(), |(index, character)| {
            index + character.len_utf8()
        });
    &token[start..end]
}

/// The baseline tokens that begin inside `start..end`, the inserted text's
/// last byte span. A token that carries trailing punctuation past the span
/// still belongs to the insertion.
fn span(tokens: &[Token<'_>], start: usize, end: usize) -> Option<Range<usize>> {
    let inside = |token: &Token<'_>| token.start >= start && token.start < end;
    let first = tokens.iter().position(inside)?;
    let last = tokens.iter().rposition(inside)?;
    Some(first..last + 1)
}

fn contained(range: &Range<usize>, span: &Range<usize>) -> bool {
    range.start >= span.start && range.end <= span.end
}

/// The gaps between the longest common subsequence of the two token lists.
/// Pure insertions and deletions are hunks too; the caller decides which to
/// read.
fn hunks(baseline: &[Token<'_>], edited: &[Token<'_>]) -> Vec<Hunk> {
    let rows = baseline.len();
    let columns = edited.len();
    let mut lengths = vec![vec![0u16; columns + 1]; rows + 1];
    for row in (0..rows).rev() {
        for column in (0..columns).rev() {
            lengths[row][column] = if baseline[row].word == edited[column].word {
                lengths[row + 1][column + 1] + 1
            } else {
                lengths[row + 1][column].max(lengths[row][column + 1])
            };
        }
    }
    let mut matches = Vec::new();
    let (mut row, mut column) = (0, 0);
    while row < rows && column < columns {
        if baseline[row].word == edited[column].word {
            matches.push((row, column));
            row += 1;
            column += 1;
        } else if lengths[row + 1][column] >= lengths[row][column + 1] {
            row += 1;
        } else {
            column += 1;
        }
    }
    let mut hunks = Vec::new();
    let (mut previous_row, mut previous_column): (Option<usize>, Option<usize>) = (None, None);
    for (row, column) in matches.into_iter().chain([(rows, columns)]) {
        let removed = previous_row.map_or(0, |previous| previous + 1);
        let added = previous_column.map_or(0, |previous| previous + 1);
        if removed < row || added < column {
            hunks.push(Hunk {
                removed: removed..row,
                added: added..column,
            });
        }
        previous_row = Some(row);
        previous_column = Some(column);
    }
    hunks
}

// Check the surrounding whitespace-delimited run too. A URL or file
// path can contain Han characters that split the replacement itself.
fn address(text: &str, offset: usize) -> bool {
    let delimiter = |c: char| c.is_whitespace() || "，。！？；（）".contains(c);
    let start = text[..offset].trim_end_matches(|c| !delimiter(c)).len();
    let run = text[start..].split(delimiter).next().unwrap_or_default();
    run.contains(['/', '\\', '@']) || run.to_ascii_lowercase().contains("www.")
}

fn han(ch: char) -> bool {
    matches!(ch, '㐀'..='鿿' | '𠀀'..='𲎯')
}

/// Only expand a one-character correction when a short, unchanged name
/// suffix has explicit boundaries on both sides, e.g. 在…上.
fn bounded_han_name(
    before: &str,
    after: &str,
    removed: &[Token<'_>],
    added: &[Token<'_>],
    pasted: Range<usize>,
) -> Option<(String, String)> {
    if removed.len() != 1 || added.len() != 1 {
        return None;
    }
    let name = |text: &str, t: &Token<'_>| {
        if !t.word.starts_with(han) || !text[..t.start].ends_with(['在', '到', '用']) {
            return None;
        }
        let suffix = &text[t.end..];
        let end = suffix.find(['上', '里', '中'])?;
        let suffix = &suffix[..end];
        if !(2..=4).contains(&suffix.chars().count()) || !suffix.chars().all(han) {
            return None;
        }
        Some(format!("{}{suffix}", t.word))
    };
    let old = name(before, &removed[0])?;
    let new = name(after, &added[0])?;
    (removed[0].start > pasted.start
        && removed[0].start + old.len() <= pasted.end
        && old.chars().skip(1).eq(new.chars().skip(1)))
    .then_some((new, old))
}

fn safe_pair(term: &str, alias: &str) -> bool {
    let word = |s: &str| {
        (2..=MAX_TERM_CHARS).contains(&s.chars().count())
            && s.split_whitespace().count() <= MAX_PHRASE_WORDS
            && s.chars()
                .all(|c| c.is_alphanumeric() || " .-_'’".contains(c))
            && s.chars().filter(|c| c.is_alphabetic()).count() >= 2
            && (!s.contains(han) || (s.chars().count() <= 6 && s.chars().all(han)))
    };
    word(term)
        && word(alias)
        && (same(term, alias)
            || !term
                .to_lowercase()
                .chars()
                .filter(|c| !c.is_ascii_digit())
                .eq(alias.to_lowercase().chars().filter(|c| !c.is_ascii_digit())))
}

/// Whether an added word can be a vocabulary term: all capitals, mixed case
/// after the first letter, letters with digits, or capitalized away from a
/// sentence start. Plain lowercase and letterless words never are.
fn name_like(token: &Token<'_>) -> bool {
    let word = token.word;
    let letters: Vec<char> = word
        .chars()
        .filter(|character| character.is_alphabetic())
        .collect();
    if letters.len() < 2 {
        return false;
    }
    // I'm, I'll, I've, and I'd are never names, however they are
    // capitalized. A name keeps its apostrophe: O'Brien, D'Angelo, O'Neil.
    if word
        .split(['\'', '’'])
        .next()
        .is_some_and(|before| before.eq_ignore_ascii_case("I"))
    {
        return false;
    }
    let lowercase = letters.iter().any(|character| character.is_lowercase());
    let uppercase = letters.iter().any(|character| character.is_uppercase());
    if uppercase && !lowercase {
        return true;
    }
    if uppercase
        && lowercase
        && word
            .char_indices()
            .any(|(index, character)| index > 0 && character.is_uppercase())
    {
        return true;
    }
    if word.chars().any(|character| character.is_ascii_digit()) {
        return true;
    }
    !token.sentence_start
        && word
            .chars()
            .next()
            .is_some_and(|first| first.is_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(term: &str, sounds_like: &[&str]) -> VocabularyEntry {
        VocabularyEntry {
            term: term.into(),
            sounds_like: sounds_like
                .iter()
                .map(|spelling| (*spelling).into())
                .collect(),
        }
    }

    fn learned(baseline: &str, inserted: &str, edited: &str) -> Vec<String> {
        learned_terms(baseline, inserted, edited, &[])
            .into_iter()
            .map(|c| c.term)
            .collect()
    }

    #[test]
    fn mixed_script_pairs_have_precise_boundaries() {
        assert_eq!(
            learned("打开openkodo官网", "openkodo", "打开OpenCode官网"),
            ["OpenCode"]
        );
        assert_eq!(
            learned("打开潘达代码", "打开潘达代码", "打开PandaCode"),
            ["PandaCode"]
        );
        assert_eq!(learned("潘达代码", "潘达代码", "PandaCode"), ["PandaCode"]);
        for (before, after, alias, term) in [
            (
                "打开openkodo官网",
                "打开OpenCode官网",
                "openkodo",
                "OpenCode",
            ),
            (
                "帮我打开潘达代码",
                "帮我打开PandaCode",
                "潘达代码",
                "PandaCode",
            ),
            ("在佳立创上打板", "在嘉立创上打板", "佳立创", "嘉立创"),
            ("打开open code", "打开OpenCode", "open code", "OpenCode"),
            (
                "查询renderkit的用法",
                "查询RenderKit的用法",
                "",
                "RenderKit",
            ),
        ] {
            assert_eq!(
                learned_terms(before, before, after, &[]),
                [Correction {
                    term: term.into(),
                    alias: alias.into()
                }],
                "{before}"
            );
        }
        let before = "打开open code";
        assert_eq!(
            learned_terms(before, before, "打开OpenCode", &[entry("OpenCode", &[])]).len(),
            1
        );
        assert!(
            learned_terms(
                before,
                before,
                "打开OpenCode",
                &[entry("OpenCode", &["Open Code"])]
            )
            .is_empty()
        );
    }

    #[test]
    fn rejects_sentences_paths_and_non_corrections() {
        for (before, after) in [
            ("打开open code", "打开OpenCode. USERNAME"),
            ("检查旧词", "检查www.ProjectX.com"),
            (
                "打开https://example.com/产品openkodo",
                "打开https://example.com/产品OpenCode",
            ),
            ("打开ABC123", "打开Abc124"),
            ("正确答案：A", "正确答案：B"),
            ("当前版本1016", "当前版本1017"),
            ("打开Obsidian", "打开Obsidian看一下"),
            ("打开应用", "打开软件"),
            ("打开软件", "打开软件"),
            ("看看v21版本", "看看v22版本"),
            ("检查原文", "检查https://example.com/ProjectX"),
            ("检查原文", "检查/Workspace/ProjectX"),
            ("检查原文", "检查custom://threads/AB12"),
            ("修改旧词", "修改它是ProjectX这样吗"),
            ("打开文档", "打开"),
            ("把这个改一下", "改为一段全新的ProjectX指令"),
        ] {
            assert!(
                learned(before, before, after).is_empty(),
                "{before} -> {after}"
            );
        }
    }

    #[test]
    fn learns_a_name_fix_mid_sentence() {
        assert_eq!(
            learned(
                "please talk to rowan ak tomorrow",
                "talk to rowan ak",
                "please talk to Raunak tomorrow",
            ),
            ["Raunak"]
        );
    }

    #[test]
    fn reads_only_the_inserted_span_in_a_surrounding_field() {
        assert_eq!(
            learned(
                "Subject: plan. talk to rowan ak before friday.",
                "talk to rowan ak",
                "Subject: plan. talk to Raunak before friday.",
            ),
            ["Raunak"]
        );
    }

    #[test]
    fn ignores_edits_outside_the_inserted_span() {
        assert_eq!(
            learned(
                "hey, my name is rowan",
                "hey, my name",
                "Hello, my name is Rowan",
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn ignores_a_plain_lowercase_fix() {
        assert_eq!(
            learned(
                "send it to rowan ak now",
                "send it to rowan ak now",
                "send it to rowan ack now",
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn ignores_sentence_start_capitalization() {
        assert_eq!(
            learned("rowan said hello", "rowan said hello", "Rowan said hello",),
            Vec::<String>::new()
        );
    }

    #[test]
    fn learns_all_caps_mixed_case_and_digit_terms() {
        assert_eq!(
            learned(
                "we use opencode daily, gpt4 now, iphone here, and nasa too",
                "we use opencode daily, gpt4 now, iphone here, and nasa too",
                "we use OpenCode daily, GPT4 now, iPhone here, and NASA too",
            ),
            ["OpenCode", "GPT4", "iPhone", "NASA"]
        );
    }

    #[test]
    fn joins_consecutive_names_into_one_phrase() {
        assert_eq!(
            learned(
                "ask rowan ak about the api",
                "ask rowan ak about the api",
                "ask Raunak Chowdhuri about the api",
            ),
            ["Raunak Chowdhuri"]
        );
    }

    #[test]
    fn ignores_a_rewrite_of_the_inserted_text() {
        assert_eq!(
            learned(
                "one two three four five six seven eight nine ten",
                "one two three four five six seven eight nine ten",
                "one Kappa beta gamma delta epsilon zeta eta theta iota",
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn ignores_fields_over_four_hundred_words() {
        let baseline = format!("{} rowan ak {}", "filler ".repeat(200), "more ".repeat(200));
        assert_eq!(
            learned(
                &baseline,
                "rowan ak",
                &baseline.replace("rowan ak", "Raunak")
            ),
            Vec::<String>::new()
        );
        let baseline = format!("{} rowan ak", "filler ".repeat(398));
        let edited = format!("{} Raunak Chowdhuri Delta", "filler ".repeat(398));
        assert_eq!(
            learned(&baseline, "rowan ak", &edited),
            Vec::<String>::new()
        );
    }

    #[test]
    fn skips_terms_already_in_the_vocabulary() {
        let known = [
            entry("raunak", &["rowan ak"]),
            entry("Someone", &["chowdhuri"]),
        ];
        assert_eq!(
            learned_terms(
                "call rowan ak, then rowan ch, then rowan q for me today",
                "call rowan ak, then rowan ch, then rowan q for me today",
                "call Raunak, then Chowdhuri, then Raunak Quinn for me today",
                &known,
            ),
            [Correction {
                term: "Raunak Quinn".into(),
                alias: "rowan q".into()
            }]
        );
    }

    #[test]
    fn returns_at_most_five_terms_in_order() {
        assert_eq!(
            learned(
                "one two three four five six seven eight nine ten eleven twelve",
                "one two three four five six seven eight nine ten eleven twelve",
                "one Alpha three Bravo five Charlie seven Delta nine Echo eleven Foxtrot",
            ),
            ["Alpha", "Bravo", "Charlie", "Delta", "Echo"]
        );
    }

    #[test]
    fn reads_the_last_occurrence_of_the_inserted_text() {
        assert_eq!(
            learned(
                "rowan ak said hi and rowan ak said hi",
                "rowan ak said hi",
                "rowan ak said hi and Raunak said hi",
            ),
            ["Raunak"]
        );
    }

    #[test]
    fn learns_a_short_correction_past_its_sixty_percent() {
        // Two of two inserted words corrected, mid-sentence: the rewrite
        // rule alone would refuse the fix this lab exists for.
        assert_eq!(
            learned("got rowan ak", "rowan ak", "got Raunak"),
            ["Raunak"]
        );
        // Three inserted words with two corrected still learns.
        assert_eq!(
            learned("hi rowan ak", "hi rowan ak", "hi Raunak"),
            ["Raunak"]
        );
    }

    #[test]
    fn ignores_a_long_rewrite() {
        // Seven of ten inserted words replaced is a rewrite, not a fix.
        assert_eq!(
            learned(
                "one two three four five six seven eight nine ten",
                "one two three four five six seven eight nine ten",
                "Alpha Bravo Charlie Delta Echo Foxtrot Golf eight nine ten",
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_im_word_is_never_a_name() {
        assert_eq!(
            learned("so im going", "im", "so I'm going"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_name_with_an_apostrophe_is_learned() {
        assert_eq!(
            learned("meet o brian today", "o brian", "meet O'Brien today"),
            ["O'Brien"]
        );
    }

    #[test]
    fn a_line_break_starts_a_sentence() {
        assert_eq!(
            learned(
                "Hi Bob,\nthanks for the notes",
                "thanks",
                "Hi Bob,\nThanks for the notes",
            ),
            Vec::<String>::new()
        );
        // A carriage return and the Unicode separators open a line too.
        for separator in ['\r', '\u{2028}', '\u{2029}'] {
            assert_eq!(
                learned(
                    &format!("Hi Bob,{separator}thanks"),
                    "thanks",
                    &format!("Hi Bob,{separator}Thanks"),
                ),
                Vec::<String>::new(),
                "{separator:?}"
            );
        }
    }

    #[test]
    fn a_colon_starts_a_sentence() {
        assert_eq!(
            learned("note: the plan", "the", "note: The plan"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_closing_quote_after_a_period_still_starts_a_sentence() {
        assert_eq!(
            learned("\"go.\" then", "then", "\"go.\" Then"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_pasted_text_matches_only_on_word_boundaries() {
        // The later "ok" begins "okay", which was in the field before the
        // paste: a fix there is not a fix of the pasted text.
        assert_eq!(learned("ok okay", "ok", "ok Okay"), Vec::<String>::new());
        // Of two whole-word occurrences, the last is still the pasted one.
        assert_eq!(learned("ok ok", "ok", "ok OK"), ["OK"]);
    }

    #[test]
    fn a_punctuation_edge_needs_no_word_boundary() {
        // The paste began at the comma inside "word,": its left edge is
        // punctuation, so only its right edge needs a boundary.
        assert_eq!(
            learned(
                "word, and rowan ak came",
                ", and rowan ak came",
                "word, and Raunak came",
            ),
            ["Raunak"]
        );
    }

    #[test]
    fn unchanged_or_missing_text_learns_nothing() {
        assert_eq!(
            learned("talk to rowan ak", "rowan ak", "talk to rowan ak"),
            Vec::<String>::new()
        );
        assert_eq!(
            learned("talk to rowan ak", "   ", "talk to Raunak"),
            Vec::<String>::new()
        );
        assert_eq!(
            learned("talk to rowan ak", "not there", "talk to Raunak"),
            Vec::<String>::new()
        );
    }
}
