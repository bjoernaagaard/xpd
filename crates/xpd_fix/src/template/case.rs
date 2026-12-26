//! Words, and the ways to write them as one name.

use xpd_rule_ir::{LetterCase, Separator};

const EVERY: &[Separator] = &[
    Separator::CaseChange,
    Separator::Dash,
    Separator::Dot,
    Separator::Slash,
    Separator::Space,
    Separator::Underscore,
];

fn symbol(separator: Separator) -> Option<char> {
    match separator {
        Separator::CaseChange => None,
        Separator::Dash => Some('-'),
        Separator::Dot => Some('.'),
        Separator::Slash => Some('/'),
        Separator::Space => Some(' '),
        Separator::Underscore => Some('_'),
    }
}

/// The words of `text`. With [`Separator::CaseChange`], a word ends before a capital after a small
/// letter, and before the last of several capitals that a small letter follows: `XMLHttp` is `XML`
/// and `Http`. A digit continues what is before it.
fn words<'t>(text: &'t str, separators: &[Separator]) -> Vec<&'t str> {
    let case_change = separators.contains(&Separator::CaseChange);
    let is_separator = |character| {
        let mut symbols = separators.iter().filter_map(|known| symbol(*known));
        symbols.any(|symbol| symbol == character)
    };
    let mut words = Vec::new();
    let mut start = 0;
    let mut since_small = 0;
    let mut previous = None;
    for (at, character) in text.char_indices() {
        if is_separator(character) {
            words.push(&text[start..at]);
            start = at + character.len_utf8();
            since_small = 0;
        } else if character.is_lowercase() {
            if since_small > 1
                && let Some((capital, _)) =
                    previous.filter(|(_, known): &(_, char)| known.is_uppercase())
                && case_change
            {
                words.push(&text[start..capital]);
                start = capital;
            }
            since_small = 0;
        } else {
            if since_small == 0 && character.is_uppercase() && case_change {
                words.push(&text[start..at]);
                start = at;
            }
            since_small += 1;
        }
        previous = Some((at, character));
    }
    words.push(&text[start..]);
    words.retain(|word| !word.is_empty());
    words
}

fn capitalized(word: &str) -> String {
    let mut characters = word.chars();
    let first = characters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(characters).collect()
}

fn lowered(words: &[&str], between: &str) -> String {
    let words: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    words.join(between)
}

/// `text` in another case. Without `separators`, each of them counts.
pub(super) fn convert(text: &str, case: LetterCase, separators: Option<&[Separator]>) -> String {
    let words = words(text, separators.unwrap_or(EVERY));
    match case {
        LetterCase::Lower => text.to_lowercase(),
        LetterCase::Upper => text.to_uppercase(),
        LetterCase::Capitalize => capitalized(text),
        LetterCase::Camel => {
            let (first, rest) = words.split_at(words.len().min(1));
            let rest = rest.iter().map(|word| capitalized(word));
            lowered(first, "") + &rest.collect::<String>()
        }
        LetterCase::Snake => lowered(&words, "_"),
        LetterCase::Kebab => lowered(&words, "-"),
        LetterCase::Pascal => words.iter().map(|word| capitalized(word)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_ends_where_the_case_changes() {
        for (text, expected) in [
            ("camelsLiveInTheDesert", "camels Live In The Desert"),
            (
                "snakes_live-in.the/desert too",
                "snakes live in the desert too",
            ),
            ("PascalIsACoolGuy", "Pascal Is A Cool Guy"),
            ("XMLHttpRequest", "XML Http Request"),
            ("whatHTML", "what HTML"),
            ("base64Encode", "base64 Encode"),
            ("HTTP2Server", "HTTP2 Server"),
            ("2FAEnabled", "2FA Enabled"),
            ("123ABC", "123ABC"),
            ("ab12CD", "ab12CD"),
            ("ab12Cd", "ab12 Cd"),
            ("ABC123DEF", "ABC123DEF"),
            ("日本a", "日本a"),
            ("日本A", "日本A"),
            ("CAFE\u{301}INE", "CAFE\u{301}INE"),
        ] {
            assert_eq!(words(text, EVERY).join(" "), expected);
        }
        let only = |separator| words("user_accountName", &[separator]);
        assert_eq!(only(Separator::Underscore), ["user", "accountName"]);
        assert_eq!(only(Separator::CaseChange), ["user_account", "Name"]);
        assert_eq!(only(Separator::Space), ["user_accountName"]);
    }

    #[test]
    fn words_join_in_every_case() {
        for (case, expected) in [
            (LetterCase::Lower, "maxiter_n"),
            (LetterCase::Upper, "MAXITER_N"),
            (LetterCase::Capitalize, "MaxIter_n"),
            (LetterCase::Camel, "maxIterN"),
            (LetterCase::Snake, "max_iter_n"),
            (LetterCase::Kebab, "max-iter-n"),
            (LetterCase::Pascal, "MaxIterN"),
        ] {
            assert_eq!(convert("maxIter_n", case, None), expected);
        }
    }
}
