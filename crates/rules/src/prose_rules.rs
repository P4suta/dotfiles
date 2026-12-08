extern crate alloc;

use alloc::vec::Vec;

pub const SENTENCE_PER_LINE: &str = "Dotfiles.SentencePerLine";
pub const MULTIPLE_SENTENCES: &str =
    "Write one sentence per line; start each sentence on its own line.";
pub const WRAPPED_SENTENCE: &str = "Write one sentence per line; keep the whole sentence on one line and split it into shorter sentences when the channel limits line length.";

/// The key in lowercase and packed little-endian, so the byte at a symbolic position is a shift rather than a read at a symbolic index.
const COAUTHOR_KEY: u128 = u128::from_le_bytes(*b"co-authored-by:\0");
const COAUTHOR_KEY_LENGTH: u32 = 15;
/// The part of a trailer that a byte belongs to, counted by the parts that the bytes before it completed.
const KEY_PART: u8 = 0;
const NAME_PART: u8 = 1;
const LOCAL_PART: u8 = 2;
const DOMAIN_PART: u8 = 3;
const TRAILING_PART: u8 = 4;

/// Recognizes a name-and-email metadata record without asserting its identity.
/// Each byte updates the state without a branch, so Kani's symbolic execution grows linearly with the line.
#[must_use]
#[expect(
    clippy::needless_bitwise_bool,
    reason = "a short-circuit operator branches, and Kani carries each branch through every later byte"
)]
pub fn coauthor_trailer(line: &[u8]) -> bool {
    // How many of the key, the name, the local part, and the domain the bytes have completed.
    let mut parts = 0_u8;
    let mut valid = true;
    let mut matched = 0;
    let mut indent = true;
    let (mut visible, mut spaced, mut filled) = (false, false, false);
    let mut rest = line;
    while let [byte, tail @ ..] = rest {
        rest = tail;
        let byte = *byte;
        let space = byte == b' ';
        let open = byte == b'<';
        let close = byte == b'>';
        let at = byte == b'@';
        let control = byte.is_ascii_control();
        let address = byte.is_ascii_graphic() & !open & !close & !at;
        let (key, name, local, domain, trailing) = (
            parts == KEY_PART,
            parts == NAME_PART,
            parts == LOCAL_PART,
            parts == DOMAIN_PART,
            parts == TRAILING_PART,
        );
        let skip = indent & space;
        let expected = (COAUTHOR_KEY >> (u8::BITS * matched)) & u128::from(u8::MAX);
        let hit = key & (expected == u128::from(byte.to_ascii_lowercase()));
        matched += u32::from(hit);
        let opens = name & open & visible & spaced;
        let separates = local & at & filled;
        let closes = domain & close & filled;
        valid &= !(key & !skip & !hit);
        valid &= !(name & close);
        valid &= !(name & control);
        valid &= !(name & open & !opens);
        valid &= !(local & !address & !separates);
        valid &= !(domain & !address & !closes);
        valid &= !(trailing & !space);
        visible |= name & !space & !open & !close & !control;
        spaced = name & space;
        filled = (filled & !separates) | (!key & !name & address);
        indent = skip;
        parts += u8::from(hit & (matched == COAUTHOR_KEY_LENGTH))
            + u8::from(opens)
            + u8::from(separates)
            + u8::from(closes);
    }
    valid & (parts == TRAILING_PART)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum Line {
    Prose,
    List,
    LeadIn,
    Boundary,
}

fn after_run(bytes: &[u8], skipped: fn(&u8) -> bool) -> &[u8] {
    bytes
        .iter()
        .position(|byte| !skipped(byte))
        .and_then(|start| bytes.get(start..))
        .unwrap_or_default()
}

/// `str::trim`, which a line between visible ASCII bytes passes unchanged without a Unicode scan.
fn trim(line: &str) -> &str {
    let bytes = line.as_bytes();
    if bytes.first().is_some_and(u8::is_ascii_graphic)
        && bytes.last().is_some_and(u8::is_ascii_graphic)
    {
        line
    } else {
        line.trim()
    }
}

/// Code, tables, HTML, and front matter reach this classifier blanked by the Markdown adapter.
#[must_use]
pub fn classify(line: &str) -> Line {
    let text = trim(line);
    let bytes = text.as_bytes();
    if text.is_empty()
        || matches!(bytes.first(), Some(b'>' | b'|'))
        || (text.starts_with("{{") && text.ends_with("}}"))
        || (bytes.first() == Some(&b'#')
            && matches!(
                after_run(bytes, |&byte| byte == b'#'),
                [] | [b' ' | b'\t', ..]
            ))
        || bytes
            .iter()
            .all(|byte| matches!(byte, b'-' | b'=' | b'*' | b'_' | b' '))
        || (((text.starts_with("**") && text.ends_with("**"))
            || (text.starts_with("__") && text.ends_with("__")))
            && !ends_sentence(text))
    {
        Line::Boundary
    } else if matches!(bytes, [b'-' | b'+' | b'*', b' ', ..])
        || (bytes.first().is_some_and(u8::is_ascii_digit)
            && matches!(
                after_run(bytes, u8::is_ascii_digit),
                [b'.' | b')', b' ', ..]
            ))
    {
        Line::List
    } else if bytes.ends_with(b":") || bytes.ends_with("：".as_bytes()) {
        Line::LeadIn
    } else {
        Line::Prose
    }
}

fn closing(character: char) -> bool {
    matches!(
        character,
        ')' | ']' | '"' | '\'' | '’' | '”' | '」' | '』' | '）' | '*' | '_'
    )
}

#[must_use]
pub fn ends_sentence(line: &str) -> bool {
    matches!(
        line.chars()
            .rev()
            .skip_while(|character| character.is_whitespace())
            .find(|&character| !closing(character)),
        Some('.' | '!' | '?' | '。' | '！' | '？')
    )
}

fn abbreviation(word: &[u8]) -> bool {
    let mut lowered = [0; "approx".len()];
    for (slot, byte) in lowered.iter_mut().zip(word) {
        *slot = byte.to_ascii_lowercase();
    }
    matches!(
        lowered.get(..word.len()),
        Some(
            b"e.g"
                | b"i.e"
                | b"etc"
                | b"vs"
                | b"cf"
                | b"approx"
                | b"no"
                | b"fig"
                | b"mr"
                | b"mrs"
                | b"ms"
                | b"dr"
                | b"st"
                | b"inc"
                | b"ltd"
                | b"u.s"
        )
    )
}

fn boundary(before: &str, character: char, after: &str) -> bool {
    if matches!(character, '。' | '！' | '？') {
        return true;
    }
    if !matches!(character, '.' | '!' | '?')
        || !before
            .chars()
            .rev()
            .find(|character| !character.is_whitespace())
            .is_some_and(|character| {
                character.is_ascii_alphanumeric()
                    || !character.is_ascii()
                    || closing(character)
                    || matches!(character, '.' | '!' | '?')
            })
        || after.chars().find(|&character| !closing(character)) != Some(' ')
    {
        return false;
    }
    if character != '.' {
        return true;
    }
    let before = before.as_bytes();
    let word = before
        .iter()
        .rposition(|&byte| !byte.is_ascii_alphanumeric() && byte != b'.')
        .map_or(Some(before), |separator| before.get(separator + 1..))
        .unwrap_or_default();
    !(abbreviation(word)
        || (!word.is_empty()
            && word
                .iter()
                .all(|&byte| byte.is_ascii_digit() || byte == b'.'))
        || (word.len() == 1 && word.iter().all(u8::is_ascii_uppercase)))
}

/// One-based character columns where another sentence starts in a visible prose line.
#[must_use]
pub fn sentence_starts(line: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    for offset in 0..line.len() {
        // Only `.`, `!`, `?`, and the UTF-8 of `。`, `！`, and `？` start a terminator, so the scan decodes no other character.
        if !matches!(
            line.as_bytes().get(offset..),
            Some(
                [b'.' | b'!' | b'?', ..]
                    | [b'\xE3', b'\x80', b'\x82', ..]
                    | [b'\xEF', b'\xBC', b'\x81' | b'\x9F', ..]
            )
        ) {
            continue;
        }
        let (before, rest) = line.split_at_checked(offset).unwrap_or_default();
        let character = rest.chars().next().unwrap_or_default();
        // Kani unrolls a scan of the empty slice past the line's end, but not one of the empty literal.
        let after = rest
            .get(character.len_utf8()..)
            .filter(|after| !after.is_empty())
            .unwrap_or_default();
        if boundary(before, character, after)
            && let Some((start, _)) = after.char_indices().find(|&(_, character)| {
                !character.is_whitespace()
                    && !closing(character)
                    && !matches!(character, '。' | '！' | '？')
            })
        {
            let column = line
                .get(..offset + character.len_utf8() + start)
                .unwrap_or_default()
                .chars()
                .count()
                + 1;
            if starts.last() != Some(&column) {
                starts.push(column);
            }
        }
    }
    starts
}

#[must_use]
pub const fn wraps(previous: Line, next: Line, terminated: bool) -> bool {
    matches!(previous, Line::Prose) && matches!(next, Line::Prose) && !terminated
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutViolation {
    MultipleSentences,
    WrappedSentence,
}

impl LayoutViolation {
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::MultipleSentences => MULTIPLE_SENTENCES,
            Self::WrappedSentence => WRAPPED_SENTENCE,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LayoutFinding {
    pub line: usize,
    pub column: usize,
    pub violation: LayoutViolation,
}

/// Layout decisions over Markdown after the adapter blanks protected spans and preserves line breaks.
#[must_use]
pub fn sentence_lines(visible: &str) -> Vec<LayoutFinding> {
    let mut findings = Vec::new();
    let mut previous = Line::Boundary;
    let mut terminated = false;
    for (index, text) in visible.lines().enumerate() {
        let mut kind = classify(text);
        if previous == Line::List && text.starts_with([' ', '\t']) && kind == Line::Prose {
            kind = Line::List;
        }
        if wraps(previous, kind, terminated) {
            findings.push(LayoutFinding {
                line: index,
                column: 1,
                violation: LayoutViolation::WrappedSentence,
            });
        }
        if kind != Line::Boundary {
            findings.extend(
                sentence_starts(text)
                    .into_iter()
                    .map(|column| LayoutFinding {
                        line: index + 1,
                        column,
                        violation: LayoutViolation::MultipleSentences,
                    }),
            );
        }
        previous = kind;
        terminated = ends_sentence(text);
    }
    findings
}

/// An exemption needs a stated reason, and an exemption that matches nothing fails as stale.
#[must_use]
pub fn exemption_valid(reason_present: bool, used: bool) -> bool {
    reason_present && used
}

/// The personal writing standard governs a destination that a personal owner holds, unless that destination forks another repository.
/// Other destinations follow their own rules.
#[must_use]
pub fn standard_applies(personal_owner: bool, fork: bool) -> bool {
    personal_owner && !fork
}

/// The repository owner a remote names: a personal or foreign GitHub owner, or an address that names no GitHub owner, such as a bare-repository hub.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Owner {
    Personal,
    Foreign,
    Unresolved,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Standard {
    Applies,
    Skips,
    /// The remotes name no destination, so the gate reports the setting that decides it.
    Undetermined,
}

/// Whether a repository's commits take the personal standard.
/// The repository's `prose.standard` setting decides when present.
/// Otherwise another remote with a foreign owner marks a fork, `origin` names the destination, and a personal GitHub remote stands in for a missing `origin` or one that names no GitHub owner.
#[must_use]
pub fn repository_standard(
    declared: Option<bool>,
    origin: Option<Owner>,
    other_personal: bool,
    other_foreign: bool,
) -> Standard {
    match (declared, origin) {
        (None, _) if other_foreign => Standard::Skips,
        (Some(true), _) | (None, Some(Owner::Personal)) => Standard::Applies,
        (Some(false), _) | (None, Some(Owner::Foreign)) => Standard::Skips,
        (None, Some(Owner::Unresolved) | None) if other_personal => Standard::Applies,
        (None, Some(Owner::Unresolved) | None) => Standard::Undetermined,
    }
}

pub const HOOK_PREFIX: &[u8] = b"prose reply --client ";

/// The command prefix that the retired prose installer registered.
#[must_use]
pub fn reply_hook(command: &[u8]) -> bool {
    command.starts_with(HOOK_PREFIX)
}

/// A hook group stays unless removing its reply handlers emptied it.
/// An existing empty group stays unchanged.
#[must_use]
pub fn keep_hook_group(before: usize, after: usize) -> bool {
    before == 0 || after != 0
}

/// The properties Kani proves for every input and the tests check over every input they list.
#[cfg(any(test, kani))]
mod proofs {
    use super::*;

    const KEY: &[u8] = b"Co-authored-by:";

    /// Returns the verdict and asserts the structure of every record that `coauthor_trailer` accepts.
    /// Each byte's field follows from the bytes before it and from where the trimmed line ends, so the checks read the line twice in order.
    /// Positions count in 16 bits, which holds every line the harnesses and tests check.
    /// The narrow positions and the branch-free updates keep Kani's symbolic execution and solver within the budget.
    #[expect(
        clippy::needless_bitwise_bool,
        reason = "a short-circuit operator branches, and Kani carries each branch through every later byte"
    )]
    pub fn spec_coauthor_trailer(line: &[u8]) -> bool {
        let accepted = coauthor_trailer(line);
        if accepted {
            let (mut control, mut end, mut last) = (false, 0_u16, None);
            let (mut index, mut rest) = (0_u16, line);
            while let [byte, tail @ ..] = rest {
                let blank = byte.is_ascii_whitespace();
                control |= byte.is_ascii_control();
                end = if blank { end } else { index + 1 };
                last = if blank { last } else { Some(*byte) };
                index += 1;
                rest = tail;
            }
            assert!(!control);
            let key_length = u16::try_from(KEY.len()).unwrap_or(u16::MAX);
            let mut trimmed = 0_u16;
            let (mut keyed, mut open, mut at) = (true, false, false);
            let (mut visible, mut closing, mut name_last) = (false, false, None);
            let (mut graphic, mut local, mut domain, mut separated) = (true, false, false, false);
            let (mut index, mut rest) = (0_u16, line);
            while let [byte, tail @ ..] = rest {
                let byte = *byte;
                let blank = byte.is_ascii_whitespace();
                let inside = ((trimmed > 0) | !blank) & (index < end);
                let key = inside & (trimmed < key_length);
                let field = inside & !key & (index + 1 < end);
                keyed &= !key
                    | KEY
                        .get(usize::from(trimmed))
                        .is_some_and(|expected| expected.eq_ignore_ascii_case(&byte));
                let opening = field & !open & (byte == b'<');
                let named = field & !open & !opening;
                let email = field & open;
                let separating = email & !at & (byte == b'@');
                visible |= named & !blank;
                closing |= named & (byte == b'>');
                name_last = if named { Some(byte) } else { name_last };
                graphic &= !email | (byte.is_ascii_graphic() & (byte != b'<') & (byte != b'>'));
                local |= email & !at & !separating;
                separated |= email & at & (byte == b'@');
                domain |= email & at;
                open |= opening;
                at |= separating;
                trimmed += u16::from(inside);
                index += 1;
                rest = tail;
            }
            assert!((trimmed >= key_length) & keyed);
            assert_eq!(last, Some(b'>'));
            assert!(open);
            if open {
                assert!(visible);
                assert_eq!(name_last, Some(b' '));
                assert!(!closing);
                assert!(graphic);
                assert!(at);
                if at {
                    assert!(local);
                    assert!(domain);
                    assert!(!separated);
                }
            }
        }
        accepted
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(65)]
    fn coauthor_records_require_exact_structure_within_64_bytes() {
        let bytes: [u8; 64] = kani::any();
        let length: usize = kani::any();
        kani::assume(length <= bytes.len());
        let accepted = spec_coauthor_trailer(&bytes[..length]);
        kani::cover!(accepted);
        kani::cover!(!accepted);
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(65)]
    fn bounded_valid_identity_fields_remain_structured_records() {
        let name: [u8; 8] = kani::any();
        let local: [u8; 4] = kani::any();
        let domain: [u8; 4] = kani::any();
        kani::assume(
            name.iter().all(u8::is_ascii_alphanumeric)
                && local.iter().all(u8::is_ascii_alphanumeric)
                && domain.iter().all(u8::is_ascii_alphanumeric),
        );
        let mut record = alloc::vec::Vec::from(KEY);
        record.push(b' ');
        record.extend_from_slice(&name);
        record.extend_from_slice(b" <");
        record.extend_from_slice(&local);
        record.push(b'@');
        record.extend_from_slice(&domain);
        record.push(b'>');
        assert!(spec_coauthor_trailer(&record));
        kani::cover!(name.iter().all(u8::is_ascii_digit));
        kani::cover!(name.iter().all(u8::is_ascii_uppercase));
    }

    pub const LINE_KINDS: [Line; 4] = [Line::Prose, Line::List, Line::LeadIn, Line::Boundary];

    pub fn spec_wraps(previous: Line, next: Line, terminated: bool) {
        let expected = matches!(
            (previous, next, terminated),
            (Line::Prose, Line::Prose, false)
        );
        assert_eq!(wraps(previous, next, terminated), expected);
    }

    pub fn spec_classification() {
        assert_eq!(classify("a"), Line::Prose);
        assert_eq!(classify("# a"), Line::Boundary);
        assert_eq!(classify("**a**"), Line::Boundary);
        assert_eq!(classify("__a__"), Line::Boundary);
        assert_eq!(classify("- a"), Line::List);
        assert_eq!(classify("1. a"), Line::List);
        assert_eq!(classify("2) a"), Line::List);
        assert_eq!(classify("a:"), Line::LeadIn);
        assert_eq!(classify("a："), Line::LeadIn);
        assert_eq!(classify("> a"), Line::Boundary);
        assert_eq!(classify("| a |"), Line::Boundary);
        assert_eq!(classify("---"), Line::Boundary);
        assert_eq!(classify("{{a}}"), Line::Boundary);
        assert_eq!(classify(""), Line::Boundary);
    }

    pub fn spec_layout(findings: &[LayoutFinding], expected: Option<LayoutViolation>) {
        assert_eq!(findings.first().map(|finding| finding.violation), expected);
        if let Some(finding) = findings.first() {
            assert_eq!(finding.line, 1);
            assert_ne!(finding.violation.message(), "");
        }
    }

    #[cfg(kani)]
    #[kani::proof]
    fn only_unterminated_adjacent_prose_lines_wrap() {
        let previous: Line = kani::any();
        let next: Line = kani::any();
        let terminated: bool = kani::any();
        spec_wraps(previous, next, terminated);
        kani::cover!(wraps(previous, next, terminated));
        kani::cover!(!wraps(previous, next, terminated));
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(8)]
    fn markdown_line_shapes_keep_their_boundaries() {
        spec_classification();
        kani::cover!(classify("a") == Line::Prose);
        kani::cover!(classify("a:") == Line::LeadIn);
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(8)]
    fn sentence_endings_keep_quoted_and_emphasized_punctuation() {
        let complete: bool = kani::any();
        let (terminated, open) = (ends_sentence("a。**"), ends_sentence("a"));
        let ends = if complete { terminated } else { open };
        assert_eq!(ends, complete);
        kani::cover!(ends);
        kani::cover!(!ends);
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(24)]
    fn english_sentence_boundaries_do_not_require_a_capital() {
        let complete: bool = kani::any();
        // Each line runs as a constant, so the choice doesn't make the scan symbolic.
        let (two, one) = (sentence_starts("go. go"), sentence_starts("go"));
        let starts = if complete { two } else { one };
        assert_eq!(starts.is_empty(), !complete);
        kani::cover!(starts.is_empty());
        kani::cover!(!starts.is_empty());
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(16)]
    fn japanese_sentence_boundaries_do_not_require_a_space() {
        let complete: bool = kani::any();
        let (two, one) = (sentence_starts("あ。い。"), sentence_starts("あ。"));
        let starts = if complete { two } else { one };
        assert_eq!(starts.is_empty(), !complete);
        kani::cover!(starts.is_empty());
        kani::cover!(!starts.is_empty());
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(24)]
    fn wrapped_prose_reports_its_first_line() {
        let wrapped: bool = kani::any();
        let (wrapping, terminated) = (sentence_lines("go\non."), sentence_lines("go.\non."));
        let findings = if wrapped { wrapping } else { terminated };
        spec_layout(
            &findings,
            wrapped.then_some(LayoutViolation::WrappedSentence),
        );
        kani::cover!(findings.is_empty());
        kani::cover!(!findings.is_empty());
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(24)]
    fn multiple_sentences_reach_the_layout_decision() {
        let multiple: bool = kani::any();
        let (two, one) = (sentence_lines("go. go"), sentence_lines("go."));
        let findings = if multiple { two } else { one };
        spec_layout(
            &findings,
            multiple.then_some(LayoutViolation::MultipleSentences),
        );
        kani::cover!(findings.is_empty());
        kani::cover!(!findings.is_empty());
    }

    pub const ORIGINS: [Option<Owner>; 4] = [
        Some(Owner::Personal),
        Some(Owner::Foreign),
        Some(Owner::Unresolved),
        None,
    ];

    pub fn spec_standard_applies(personal: bool, fork: bool) {
        assert_eq!(standard_applies(personal, fork), personal && !fork);
    }

    pub fn spec_exemption_valid(reason: bool, used: bool) {
        assert_eq!(exemption_valid(reason, used), reason && used);
    }

    /// A declared standard wins, a foreign remote marks a fork, and only remotes that name no destination leave it undetermined.
    pub fn spec_repository_standard(
        declared: Option<bool>,
        origin: Option<Owner>,
        personal: bool,
        foreign: bool,
    ) {
        let standard = repository_standard(declared, origin, personal, foreign);
        if let Some(declared) = declared {
            assert_eq!(
                standard,
                if declared {
                    Standard::Applies
                } else {
                    Standard::Skips
                }
            );
        } else {
            let unresolved = matches!(origin, Some(Owner::Unresolved) | None);
            assert_eq!(
                standard == Standard::Applies,
                !foreign && (origin == Some(Owner::Personal) || (unresolved && personal))
            );
            assert_eq!(
                standard == Standard::Undetermined,
                unresolved && !personal && !foreign
            );
            assert!(origin != Some(Owner::Foreign) || standard == Standard::Skips);
        }
    }

    pub fn spec_hook_group(before: usize, after: usize) {
        assert_eq!(!keep_hook_group(before, after), before != 0 && after == 0);
    }

    pub fn spec_reply_hook(command: &[u8]) {
        assert_eq!(
            reply_hook(command),
            command.get(..HOOK_PREFIX.len()) == Some(HOOK_PREFIX)
        );
    }

    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(23)]
    fn reply_hook_matching_checks_the_complete_prefix_and_preserves_other_commands() {
        const LENGTH: usize = HOOK_PREFIX.len() + 1;
        let command: [u8; LENGTH] = kani::any();
        let length = usize::from(kani::any::<u8>()) % (LENGTH + 1);
        spec_reply_hook(&command[..length]);
        kani::cover!(reply_hook(&command));
        kani::cover!(!reply_hook(&command));
    }

    #[cfg(kani)]
    #[kani::proof]
    fn only_personal_non_fork_destinations_take_the_standard_and_exemptions_need_a_reason_and_a_match()
     {
        let first: bool = kani::any();
        let second: bool = kani::any();
        spec_standard_applies(first, second);
        spec_exemption_valid(first, second);
        let applies = standard_applies(first, second);
        let exempt = exemption_valid(first, second);
        kani::cover!(applies);
        kani::cover!(!exempt & first);
    }

    #[cfg(kani)]
    #[kani::proof]
    fn a_declared_standard_wins_and_an_unresolved_destination_is_reported() {
        let declared: Option<bool> = kani::any();
        let origin = ORIGINS[usize::from(kani::any::<u8>() % 4)];
        let personal: bool = kani::any();
        let foreign: bool = kani::any();
        spec_repository_standard(declared, origin, personal, foreign);
        let standard = repository_standard(declared, origin, personal, foreign);
        kani::cover!(standard == Standard::Applies && origin.is_none());
        kani::cover!(standard == Standard::Skips && declared.is_none());
        kani::cover!(standard == Standard::Undetermined);
    }

    #[cfg(kani)]
    #[kani::proof]
    fn only_groups_emptied_by_reply_removal_are_dropped() {
        let before: usize = kani::any();
        let after: usize = kani::any();
        spec_hook_group(before, after);
        let keep = keep_hook_group(before, after);
        let has_handlers = keep & (after != 0);
        let originally_empty = keep & (before == 0);
        kani::cover!(has_handlers);
        kani::cover!(originally_empty);
        kani::cover!(!keep);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_line_is_structural_only_when_its_whole_shape_matches() {
        use super::{Line, classify};
        for line in [
            "{{ partial",
            "partial }}",
            "#hashtag text",
            "**Note** this applies.",
            "__init__ is special",
            "Text ends **bold**",
        ] {
            assert_eq!(classify(line), Line::Prose, "{line}");
        }
    }

    #[test]
    fn each_layout_violation_carries_its_own_message() {
        use super::{LayoutViolation, MULTIPLE_SENTENCES, WRAPPED_SENTENCE};
        assert_eq!(
            LayoutViolation::MultipleSentences.message(),
            MULTIPLE_SENTENCES
        );
        assert_eq!(LayoutViolation::WrappedSentence.message(), WRAPPED_SENTENCE);
    }

    #[test]
    fn only_an_indented_line_after_a_list_item_continues_the_item() {
        use super::{LayoutFinding, LayoutViolation, sentence_lines};
        assert_eq!(
            sentence_lines("- First item\n  continues here\n  and ends here"),
            []
        );
        assert_eq!(
            sentence_lines("First line\n  second line"),
            [LayoutFinding {
                line: 1,
                column: 1,
                violation: LayoutViolation::WrappedSentence,
            }]
        );
    }

    #[test]
    fn sentence_starts_name_the_one_based_column_of_each_next_sentence() {
        for (line, expected) in [
            ("One. Two", &[6][..]),
            ("One.  Two", &[7]),
            ("One. (Two) three.", &[6]),
            ("Wait! Now? Yes.", &[7, 12]),
            ("一。二。", &[3]),
            ("一。 二", &[4]),
            ("One.", &[]),
        ] {
            assert_eq!(super::sentence_starts(line), expected, "{line}");
        }
    }

    #[test]
    fn only_structured_coauthor_records_are_metadata() {
        for (line, expected) in [
            ("Co-authored-by: A. Human <a@example.com>", true),
            ("co-AUTHORED-by: Person <person@host>", true),
            (" Co-authored-by: Bot [bot] <bot+id@example.com> ", true),
            ("Note: First. Second.", false),
            ("Co-authored-by: First. Second.", false),
            ("Co-authored-by: <a@example.com>", false),
            ("Co-authored-by: Person<a@example.com>", false),
            ("Co-authored-by: Person <@example.com>", false),
            ("Co-authored-by: Person <a@>", false),
            ("Co-authored-by: Person <a@@example.com>", false),
            ("Co-authored-by: Person <a@example.com> More prose.", false),
            ("Co-authored-by: Person <a@example.com>\n", false),
            ("Co-authored-by: Person <a b@example.com>", false),
            ("Co-authored-by: A>B <a@example.com>", false),
            ("Co-authored-by: A<B <a@example.com>", false),
        ] {
            assert_eq!(super::coauthor_trailer(line.as_bytes()), expected, "{line}");
            super::proofs::spec_coauthor_trailer(line.as_bytes());
        }
    }

    use super::{
        HOOK_PREFIX, LayoutViolation, Line, classify, ends_sentence, proofs, reply_hook,
        sentence_lines, sentence_starts,
    };
    use crate::domain::flags;

    #[test]
    fn every_input_meets_the_specifications() {
        proofs::spec_classification();
        for previous in proofs::LINE_KINDS {
            for next in proofs::LINE_KINDS {
                for terminated in [false, true] {
                    proofs::spec_wraps(previous, next, terminated);
                }
            }
        }
        let declarations = [None, Some(false), Some(true)];
        for [first, second] in flags() {
            proofs::spec_standard_applies(first, second);
            proofs::spec_exemption_valid(first, second);
            for declared in declarations {
                for origin in proofs::ORIGINS {
                    proofs::spec_repository_standard(declared, origin, first, second);
                }
            }
        }
        for before in [0, 1, usize::MAX] {
            for after in [0, 1, usize::MAX] {
                proofs::spec_hook_group(before, after);
            }
        }
        for command in [
            &b"prose reply --client claude"[..],
            &b"prose reply --client codex"[..],
            &b"skill-ops stop"[..],
            &b"prose check --channel document guide.md"[..],
            &b"echo prose reply --client claude"[..],
        ] {
            proofs::spec_reply_hook(command);
        }
        for length in 0..HOOK_PREFIX.len() {
            assert!(!reply_hook(&HOOK_PREFIX[..length]));
        }
        assert!(reply_hook(HOOK_PREFIX));
    }

    #[test]
    fn prose_layout_uses_sentence_terminators_in_both_languages() {
        for line in [
            "a.",
            "a!",
            "a?",
            "あ。",
            "あ！",
            "あ？",
            "a.)",
            "あ。」",
            "**a.**",
        ] {
            assert!(ends_sentence(line), "{line}");
        }
        for line in ["", "a", "あ", "a:", "あ："] {
            assert!(!ends_sentence(line), "{line}");
        }
        for line in [
            "go. next",
            "go! next",
            "go? next",
            "読む。書く。",
            "読む。 書く。",
            "読む！書く？",
            "漢字. next",
            "かな! next",
            "確認? next",
            "go... next",
            "go?! next",
        ] {
            assert_eq!(sentence_starts(line).len(), 1, "{line}");
        }
        for line in [
            "Use e.g. Vale.",
            "Version 1.2. Then",
            "1. Install it.",
            "Use a.b now.",
            "Go!",
            "Done.",
        ] {
            assert!(sentence_starts(line).is_empty(), "{line}");
        }
        assert_eq!(classify(". text"), Line::Prose);
        proofs::spec_layout(
            &sentence_lines("go\non."),
            Some(LayoutViolation::WrappedSentence),
        );
        proofs::spec_layout(
            &sentence_lines("go. next"),
            Some(LayoutViolation::MultipleSentences),
        );
    }

    #[test]
    fn structural_lines_and_paragraph_breaks_do_not_wrap() {
        for text in [
            "a.\nb.",
            "a\n\nb.",
            "# a\nb.",
            "**a**\nb.",
            "a:\nb.",
            "a：\nb.",
            "- a\n  b.",
            "1. a\n   b.",
            "a\n- b.",
            "> a\n> b.",
            "| a |\n| b |",
            "a\n",
        ] {
            assert!(sentence_lines(text).is_empty(), "{text}");
        }
        let findings = sentence_lines("\na\nb.");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 2);
        assert_eq!(findings[0].column, 1);
    }

    /// The scanning forms that the single-pass decisions replaced, kept as differential oracles.
    mod reference {
        use crate::prose_rules::{Line, closing};
        use alloc::vec::Vec;

        const ABBREVIATIONS: [&str; 16] = [
            "e.g", "i.e", "etc", "vs", "cf", "approx", "no", "fig", "mr", "mrs", "ms", "dr", "st",
            "inc", "ltd", "u.s",
        ];
        const COAUTHOR_KEY: &[u8] = b"Co-authored-by:";

        pub fn coauthor_trailer(line: &[u8]) -> bool {
            if line.iter().any(u8::is_ascii_control) {
                return false;
            }
            let line = line.trim_ascii();
            let Some(key) = line.get(..COAUTHOR_KEY.len()) else {
                return false;
            };
            if !key.eq_ignore_ascii_case(COAUTHOR_KEY) {
                return false;
            }
            let Some(fields) = line.get(COAUTHOR_KEY.len()..) else {
                return false;
            };
            let fields = fields.trim_ascii();
            let Some(fields) = fields.strip_suffix(b">") else {
                return false;
            };
            let Some(open) = fields.iter().rposition(|&byte| byte == b'<') else {
                return false;
            };
            let Some((name, address)) = fields.split_at_checked(open) else {
                return false;
            };
            let Some(email) = address.strip_prefix(b"<") else {
                return false;
            };
            if !name.ends_with(b" ")
                || name.trim_ascii().is_empty()
                || name.iter().any(|&byte| matches!(byte, b'<' | b'>'))
                || email
                    .iter()
                    .any(|byte| !byte.is_ascii_graphic() || matches!(byte, b'<' | b'>'))
            {
                return false;
            }
            let mut parts = email.split(|&byte| byte == b'@');
            parts.next().is_some_and(|part| !part.is_empty())
                && parts.next().is_some_and(|part| !part.is_empty())
                && parts.next().is_none()
        }

        pub fn classify(line: &str) -> Line {
            let text = line.trim();
            if text.is_empty()
                || text.starts_with(['>', '|'])
                || (text.starts_with("{{") && text.ends_with("}}"))
                || (text.starts_with('#')
                    && (text.trim_start_matches('#').is_empty()
                        || text.trim_start_matches('#').starts_with([' ', '\t'])))
                || text
                    .chars()
                    .all(|character| matches!(character, '-' | '=' | '*' | '_' | ' '))
                || (((text.starts_with("**") && text.ends_with("**"))
                    || (text.starts_with("__") && text.ends_with("__")))
                    && !ends_sentence(text))
            {
                Line::Boundary
            } else if text
                .strip_prefix(['-', '+', '*'])
                .is_some_and(|rest| rest.starts_with(' '))
                || (text.starts_with(|character: char| character.is_ascii_digit())
                    && text
                        .trim_start_matches(|character: char| character.is_ascii_digit())
                        .strip_prefix(['.', ')'])
                        .is_some_and(|rest| rest.starts_with(' ')))
            {
                Line::List
            } else if text.ends_with([':', '：']) {
                Line::LeadIn
            } else {
                Line::Prose
            }
        }

        pub fn ends_sentence(line: &str) -> bool {
            line.trim_end()
                .trim_end_matches(closing)
                .ends_with(['.', '!', '?', '。', '！', '？'])
        }

        fn boundary(before: &str, character: char, after: &str) -> bool {
            if matches!(character, '。' | '！' | '？') {
                return true;
            }
            if !matches!(character, '.' | '!' | '?')
                || !before
                    .trim_end()
                    .chars()
                    .next_back()
                    .is_some_and(|character| {
                        character.is_ascii_alphanumeric()
                            || !character.is_ascii()
                            || closing(character)
                            || matches!(character, '.' | '!' | '?')
                    })
                || !after.trim_start_matches(closing).starts_with(' ')
            {
                return false;
            }
            if character != '.' {
                return true;
            }
            let word = before
                .rsplit(|character: char| !character.is_ascii_alphanumeric() && character != '.')
                .next()
                .unwrap_or_default();
            !(ABBREVIATIONS
                .iter()
                .any(|abbreviation| word.eq_ignore_ascii_case(abbreviation))
                || (!word.is_empty()
                    && word
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'.'))
                || (word.len() == 1 && word.bytes().all(|byte| byte.is_ascii_uppercase())))
        }

        pub fn sentence_starts(line: &str) -> Vec<usize> {
            let mut starts = Vec::new();
            for (offset, character) in line.char_indices() {
                let before = line.get(..offset).unwrap_or_default();
                let after = line
                    .get(offset + character.len_utf8()..)
                    .unwrap_or_default();
                if boundary(before, character, after)
                    && let Some((start, _)) = after.char_indices().find(|&(_, character)| {
                        !character.is_whitespace()
                            && !closing(character)
                            && !matches!(character, '。' | '！' | '？')
                    })
                {
                    let column = line
                        .get(..offset + character.len_utf8() + start)
                        .unwrap_or_default()
                        .chars()
                        .count()
                        + 1;
                    if starts.last() != Some(&column) {
                        starts.push(column);
                    }
                }
            }
            starts
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri takes hours over every short line")]
    fn single_pass_line_decisions_match_their_scanning_reference() {
        const TOKENS: [&str; 42] = [
            "", " ", "\t", "\u{3000}", ".", ". ", "!", "! ", "?", "? ", "。", "！", "？", ")", "’",
            "」", "）", "*", "**", "_", "a", " a", "Z", "1", "1.2", "#", "- ", "+ ", "1. ", ">",
            "|", "{{", "}}", ":", "：", "あ", "Ａ", "é", "e.g", "Mrs", "approx", "approxx",
        ];
        let mut line = alloc::string::String::new();
        for first in TOKENS {
            for second in TOKENS {
                for third in TOKENS {
                    line.clear();
                    line.push_str(first);
                    line.push_str(second);
                    line.push_str(third);
                    assert_eq!(classify(&line), reference::classify(&line), "{line:?}");
                    assert_eq!(
                        ends_sentence(&line),
                        reference::ends_sentence(&line),
                        "{line:?}"
                    );
                    assert_eq!(
                        sentence_starts(&line),
                        reference::sentence_starts(&line),
                        "{line:?}"
                    );
                }
            }
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri takes hours over every short record")]
    fn single_pass_coauthor_records_match_their_scanning_reference() {
        const BYTES: [u8; 13] = [
            b' ', b'a', b'A', b'<', b'>', b'@', b'.', b':', b'-', b'\t', 0, 0x7F, 0x80,
        ];
        let edits = |record: &[u8]| {
            let mut edited = alloc::vec::Vec::new();
            for index in 0..=record.len() {
                let (head, tail) = record.split_at(index);
                edited.push([head, tail.get(1..).unwrap_or_default()].concat());
                for byte in BYTES {
                    edited.push([head, &[byte], tail].concat());
                    edited.push([head, &[byte], tail.get(1..).unwrap_or_default()].concat());
                }
            }
            edited
        };
        for record in [
            &b"Co-authored-by: a <b@c>"[..],
            b" co-AUTHORED-BY:a\x80  <b.c@d> ",
        ] {
            for once in edits(record) {
                for twice in edits(&once) {
                    assert_eq!(
                        super::coauthor_trailer(&twice),
                        reference::coauthor_trailer(&twice),
                        "{:?}",
                        alloc::string::String::from_utf8_lossy(&twice)
                    );
                }
            }
        }
    }
}
