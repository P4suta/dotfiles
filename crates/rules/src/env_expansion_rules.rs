extern crate alloc;
use self::alloc::string::String;

/// The path environment values a managed tool reads must hold expanded paths, not templates another layer must expand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    Admit,
    Refuse,
}

#[must_use]
pub fn verdict(unexpanded: bool) -> Verdict {
    if unexpanded {
        Verdict::Refuse
    } else {
        Verdict::Admit
    }
}
/// What a tool does with a value that still holds a variable reference.
pub const NEXT_ACTION: &str = "Export the variable with the path expanded by the shell that sets it, not a template another layer must expand.";

/// The variable reference a value still holds, such as `$name`, `${name}`, or `%NAME%`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference(String);

impl Reference {
    /// The reference text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The braces around the name of a `${name}` reference.
const BRACE_EDGES: usize = 2;
/// The letters a variable name holds, which a reference may use once it has started.
fn name_letter(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// How many name letters `bytes` holds from `start`.
fn name_length(bytes: &[u8], start: usize) -> usize {
    bytes
        .iter()
        .skip(start)
        .take_while(|c| name_letter(**c))
        .count()
}

/// The first unexpanded variable reference in a value: `$name`, `${name}`, or `%NAME%`.
///
/// Kani: proved through `marker_range` for every byte string up to 4 bytes, with both ends of the range on character boundaries of every UTF-8 value.
#[must_use]
pub fn marker(value: &str) -> Option<Reference> {
    marker_range(value.as_bytes())
        .and_then(|range| value.get(range))
        .map(|found| Reference(String::from(found)))
}

/// Where the first variable reference lies in the bytes of a value, which the verifier checks without UTF-8 validation.
///
/// Kani: proved for inputs up to 4 bytes.
fn marker_range(bytes: &[u8]) -> Option<core::ops::Range<usize>> {
    for (index, &byte) in bytes.iter().enumerate() {
        let name = index + 1;
        let end = match byte {
            b'$' if matches!(bytes.get(name), Some(b'{')) => {
                let length = name_length(bytes, name + 1);
                (length > 0 && bytes.get(name + 1 + length) == Some(&b'}'))
                    .then_some(name + length + BRACE_EDGES)
            }
            b'$' if matches!(bytes.get(name), Some(letter) if letter.is_ascii_alphabetic() || *letter == b'_') => {
                Some(name + name_length(bytes, name))
            }
            b'%' if matches!(bytes.get(name), Some(letter) if letter.is_ascii_alphabetic()) => {
                let length = name_length(bytes, name);
                (bytes.get(name + length) == Some(&b'%')).then_some(name + length + 1)
            }
            _ => None,
        };
        if let Some(end) = end {
            return Some(index..end);
        }
    }
    None
}

/// The properties Kani proves for every input and the tests check over every input they list.
#[cfg(any(test, kani))]
mod proofs {
    use super::*;

    fn reference_marker(bytes: &[u8]) -> Option<&[u8]> {
        for start in 0..bytes.len() {
            let tail = bytes.get(start..)?;
            let (name, close) = match tail {
                [b'$', b'{', ..] => (2, Some(b'}')),
                [b'$', first, ..] if first.is_ascii_alphabetic() || *first == b'_' => (1, None),
                [b'%', first, ..] if first.is_ascii_alphabetic() => (1, Some(b'%')),
                _ => continue,
            };
            let letters = tail
                .get(name..)?
                .iter()
                .take_while(|letter| letter.is_ascii_alphanumeric() || **letter == b'_')
                .count();
            if letters == 0 {
                continue;
            }
            let end = name + letters;
            if let Some(close) = close {
                if tail.get(end) == Some(&close) {
                    return bytes.get(start..start + end + 1);
                }
            } else {
                return bytes.get(start..start + end);
            }
        }
        None
    }

    /// A reference starts and ends with ASCII, so both ends of its range are character boundaries of any string.
    pub fn spec_marker_range(bytes: &[u8]) -> bool {
        let found = marker_range(bytes).and_then(|range| bytes.get(range));
        assert_eq!(found, reference_marker(bytes));
        if let Some(found) = found {
            assert!(found.first().is_some_and(u8::is_ascii));
            assert!(found.last().is_some_and(u8::is_ascii));
        }
        found.is_some()
    }

    #[cfg(test)]
    pub fn spec_marker(value: &str) -> bool {
        let found = marker(value);
        assert_eq!(
            found.as_ref().map(|found| found.as_str().as_bytes()),
            reference_marker(value.as_bytes())
        );
        assert_eq!(found.is_some(), spec_marker_range(value.as_bytes()));
        found.is_some()
    }

    /// Whether `str::is_char_boundary` accepts `index` in a string of these bytes: an end of the string, or a byte that starts a character.
    pub fn spec_char_boundary(bytes: &[u8], index: usize) -> bool {
        index == bytes.len() || bytes.get(index).is_some_and(|byte| byte & 0xC0 != 0x80)
    }

    /// Every byte string, valid UTF-8 or not, meets the specification, and `marker` reads only the bytes of its value.
    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(6)]
    fn variable_markers_match_the_byte_specification_through_four_bytes() {
        let bytes: [u8; 4] = kani::any();
        // Each length takes its own concrete prefix, which keeps the verifier's model small.
        for length in 0..=bytes.len() {
            let found = spec_marker_range(&bytes[..length]);
            kani::cover!(found);
            kani::cover!(!found);
        }
    }

    /// Every character's first byte starts a character, and only a one-byte character holds an ASCII byte.
    ///
    /// In a UTF-8 value, an ASCII byte is then a whole character, and the byte after it starts the next one.
    /// A reference range starts and ends with ASCII, so `str::get` accepts both of its ends in every UTF-8 value, and `marker` copies the range whole.
    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(5)]
    fn every_character_starts_a_boundary_and_holds_ascii_only_alone() {
        let character: char = kani::any();
        let mut buffer = [0; 4];
        let length = character.encode_utf8(&mut buffer).len();
        assert!(spec_char_boundary(&buffer, 0));
        let ascii = (0..length).any(|index| buffer.get(index).is_some_and(u8::is_ascii));
        assert_eq!(ascii, length == 1);
        kani::cover!(ascii);
        kani::cover!(length == 4);
    }

    /// `marker` copies the reference that the bytes of its value hold, which the byte-level proof places on character boundaries.
    ///
    /// The values are constants, because UTF-8 validation of symbolic bytes exceeds the proof budget.
    #[cfg(kani)]
    #[kani::proof]
    #[kani::unwind(8)]
    fn a_value_copies_the_reference_its_bytes_hold() {
        // Each value is its own call, because a loop over an array of strings hides their contents from the verifier.
        let copies = |value: &str| {
            let found = marker(value);
            let range = marker_range(value.as_bytes());
            assert_eq!(found.is_some(), range.is_some());
            assert_eq!(
                found.as_ref().map(|reference| reference.0.as_str()),
                range.and_then(|range| value.get(range))
            );
            found.is_some()
        };
        kani::cover!(copies("é${a}"));
        kani::cover!(!copies("a%"));
    }

    /// The verdict never admits a value that still holds a variable reference.
    pub fn spec_verdict(unexpanded: bool) {
        let result = verdict(unexpanded);
        let expected = if unexpanded {
            Verdict::Refuse
        } else {
            Verdict::Admit
        };
        assert_eq!(result, expected);
        assert!(NEXT_ACTION.len() > 1);
    }

    #[cfg(kani)]
    #[kani::proof]
    fn unexpanded_values_are_never_admitted() {
        let unexpanded: bool = kani::any();
        spec_verdict(unexpanded);
        let result = verdict(unexpanded);
        kani::cover!(result == Verdict::Admit);
        kani::cover!(result == Verdict::Refuse);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_markers_enumerate_a_small_alphabet_through_four_bytes() {
        for bytes in crate::domain::words(b"$%{}a", 4) {
            proofs::spec_marker(core::str::from_utf8(&bytes).unwrap());
        }
    }

    #[test]
    fn character_boundaries_read_from_bytes_as_str_reads_them() {
        const TOKENS: [&str; 6] = ["$", "%", "a", "é", "界", "😀"];
        let alphabet: alloc::vec::Vec<u8> = (0..).zip(TOKENS).map(|(index, _)| index).collect();
        for word in crate::domain::words(&alphabet, 4) {
            let value: String = word
                .iter()
                .filter_map(|&index| TOKENS.get(usize::from(index)).copied())
                .collect();
            for index in 0..=value.len() + 1 {
                assert_eq!(
                    proofs::spec_char_boundary(value.as_bytes(), index),
                    value.is_char_boundary(index),
                    "{value:?} {index}"
                );
            }
            proofs::spec_marker(&value);
        }
    }

    #[test]
    fn every_input_meets_the_verdict_specification() {
        for [unexpanded] in crate::domain::flags() {
            super::proofs::spec_verdict(unexpanded);
        }
    }

    #[test]
    fn every_marker_form_is_found() {
        for (value, expected) in [
            ("D:\\cargo$k", Some("$k")),
            ("D:/cargo/${name}/x", Some("${name}")),
            ("prefix %NAME% suffix", Some("%NAME%")),
            ("$UNDER_SCORE1", Some("$UNDER_SCORE1")),
            ("a$b c$d", Some("$b")),
            ("é${a}界", Some("${a}")),
        ] {
            assert_eq!(
                marker(value).as_ref().map(Reference::as_str),
                expected,
                "{value}"
            );
        }
    }

    #[test]
    fn expanded_values_have_no_marker() {
        for value in [
            "D:\\cargo\\lane",
            "D:/cargo/lane",
            "100%",
            "cost: $5",
            "$",
            "${}",
            "%",
            "%1two%",
            "",
        ] {
            assert_eq!(marker(value), None, "{value}");
        }
    }
}
