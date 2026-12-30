//! Snippets ("my address" → the full address) and saying "send it" at the end of a message.
//! Both are decided on this computer from the transcript, before any AI sees it.

use serde::{Deserialize, Serialize};

/// Saying `say` (alone, or after "insert" / "paste") pastes `text` exactly as saved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub say: String,
    pub text: String,
}

pub const MAX_SNIPPETS: usize = 200;
/// Longest saved text, in characters.
pub const MAX_TEXT: usize = 20_000;

/// Lowercase words without punctuation, so "My address." and "my address" are the same.
fn key(t: &str) -> String {
    t.to_lowercase().replace(['\'', '\u{2019}'], "").split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Trims, drops unusable entries, and keeps the first of two that would answer to the same words.
pub fn normalized(list: &[Snippet]) -> Vec<Snippet> {
    let mut seen = std::collections::HashSet::new();
    list.iter()
        .map(|s| Snippet { say: s.say.split_whitespace().collect::<Vec<_>>().join(" "), text: s.text.trim_end().chars().take(MAX_TEXT).collect() })
        .filter(|s| !s.text.trim().is_empty() && !key(&s.say).is_empty() && seen.insert(key(&s.say)))
        .take(MAX_SNIPPETS)
        .collect()
}

/// The saved text when the whole dictation is a snippet's phrase. Never inside a longer sentence:
/// "send it to my address" stays what was said.
pub fn matching<'a>(list: &'a [Snippet], spoken: &str) -> Option<&'a str> {
    let said = key(spoken);
    let find = |k: &str| list.iter().find(|s| !k.is_empty() && key(&s.say) == k).map(|s| s.text.as_str());
    find(&said).or_else(|| ["insert ", "paste "].iter().find_map(|p| said.strip_prefix(p)).and_then(find))
}

/// Takes a closing "send it" / "press enter" off the transcript: (what is left, whether to send).
/// It has to be a sentence of its own after something else, so "when it's ready, send it" and a
/// message that is only "Send it." are typed as they are.
pub fn split_send(spoken: &str) -> (String, bool) {
    let body = spoken.trim_end().trim_end_matches(['.', '!', ',']).trim_end();
    let cut = body.rfind(['.', '!', '?', '\n', '…']).map(|i| i + body[i..].chars().next().map_or(1, char::len_utf8));
    if let Some(cut) = cut {
        let (before, last) = body.split_at(cut);
        if matches!(key(last).as_str(), "send it" | "send message" | "send the message" | "press enter" | "hit enter" | "press return") && !key(before).is_empty() {
            return (before.trim_end().to_string(), true);
        }
    }
    (spoken.to_string(), false)
}

/// Return is only ever pressed in chat apps and AI assistants: in a terminal it would run what was typed.
pub fn may_send(context: Option<&str>) -> bool {
    matches!(context, Some("chat" | "ai"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(say: &str, text: &str) -> Snippet {
        Snippet { say: say.into(), text: text.into() }
    }

    #[test]
    fn a_phrase_said_alone_gives_its_text() {
        let list = [s("my address", "1 Main St\nSpringfield"), s("Bob's link", "https://example.com/bob")];
        assert_eq!(matching(&list, "My address."), Some("1 Main St\nSpringfield"));
        assert_eq!(matching(&list, "Insert my address"), Some("1 Main St\nSpringfield"));
        assert_eq!(matching(&list, "bobs link!"), Some("https://example.com/bob"));
        assert_eq!(matching(&list, "Bob\u{2019}s link"), Some("https://example.com/bob"));
    }

    #[test]
    fn a_phrase_inside_a_sentence_is_just_words() {
        let list = [s("my address", "x")];
        for t in ["send it to my address", "my address is wrong", "", "...", "insert"] {
            assert_eq!(matching(&list, t), None, "{t:?}");
        }
    }

    #[test]
    fn a_snippet_that_starts_with_insert_still_works() {
        assert_eq!(matching(&[s("insert coin", "🪙")], "Insert coin."), Some("🪙"));
    }

    #[test]
    fn unusable_and_repeated_snippets_are_dropped() {
        let n = normalized(&[s("  my   address ", "a\n"), s("My address!", "b"), s("...", "c"), s("empty", "  "), s("", "d")]);
        assert_eq!(n, vec![s("my address", "a")]);
        assert_eq!(normalized(&[s("x", &"é".repeat(MAX_TEXT + 5))])[0].text.chars().count(), MAX_TEXT);
    }

    #[test]
    fn send_it_must_be_its_own_sentence() {
        assert_eq!(split_send("See you at three. Send it."), ("See you at three.".into(), true));
        assert_eq!(split_send("Are you coming? Press enter"), ("Are you coming?".into(), true));
        assert_eq!(split_send("First line\nsend it"), ("First line".into(), true));
        assert_eq!(split_send("Très bien… Send it!"), ("Très bien…".into(), true));
        for t in ["Send it.", "When it's ready, send it.", "Write the draft and send it", "Finish. Then send it.", "", "?", "... send it"] {
            assert_eq!(split_send(t), (t.to_string(), false), "{t:?}");
        }
    }

    #[test]
    fn return_is_never_pressed_in_a_terminal_or_an_unknown_app() {
        assert!(may_send(Some("chat")) && may_send(Some("ai")));
        for c in [None, Some("code"), Some("email"), Some("docs")] {
            assert!(!may_send(c), "{c:?}");
        }
    }
}
