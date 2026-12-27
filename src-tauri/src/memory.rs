//! Context linking for Prompt Mode: finds earlier prompts about the same problem in History, so a
//! new prompt can say what was already asked and learned. Runs on this computer (a word-overlap
//! search over at most 500 entries, well under a millisecond per lookup) and stores nothing of its
//! own: clearing History clears it.
//!
//! Only prompts written with the AI in use now are linked, so no words go to a company that hasn't
//! had them already.

use crate::settings::HistoryItem;
use std::collections::{HashMap, HashSet};

/// At most this many earlier prompts go into a new one.
const MAX_LINKS: usize = 3;
const DAY_MS: u64 = 86_400_000;

/// Words that say nothing about which problem it is.
const COMMON: &str = "a about above actually add after again all also always am an and another any anything app are as ask at \
back be because been before being best better both but by call can change check come could create did different do does doing done \
don down each else even every everything fast feature few find first fix for from get getting give go going gonna good got had has have having \
he help her here him his how i if in into is issue it its just keep kind know last let like little look lot make making many \
maybe me mean might more most much must my need never new next nice no not now of off ok okay on one only or other our out over \
part people please possible previous probably problem project prompt put question quick quickly really right run said same say see set she should show \
since so some someone something sort start still stuff such sure take task tell than thank thanks that the their them then there \
these they thing things think this those through time to today too try trying two uh um under up us use used user using very \
want wanted was way we well went were what when where whether which while who why will with without work working works would \
write yeah yes yet you your work great simple update version able around code file page test tests build user users";

/// The words that identify a problem: lower case, common words dropped, plurals and endings folded
/// ("updates", "updated" and "updating" match).
pub fn keywords(text: &str) -> HashSet<String> {
    let common: HashSet<&str> = COMMON.split_whitespace().collect();
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2 && !common.contains(w) && !w.chars().all(|c| c.is_ascii_digit()))
        .map(stem)
        .filter(|w| !common.contains(w.as_str()))
        .collect()
}

fn stem(w: &str) -> String {
    for end in ["ing", "ed", "es", "s"] {
        if let Some(base) = w.strip_suffix(end) {
            if base.chars().count() >= 4 {
                return base.trim_end_matches('e').to_string();
            }
        }
    }
    if w.chars().count() > 4 { w.trim_end_matches('e').to_string() } else { w.to_string() }
}

/// Any of these phrases is in the text, as whole words.
pub fn says(text: &str, phrases: &[&str]) -> bool {
    let t: String = text.to_lowercase().replace('\u{2019}', "'").chars().map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' }).collect();
    let t = format!(" {} ", t.split_whitespace().collect::<Vec<_>>().join(" "));
    phrases.iter().any(|p| t.contains(&format!(" {p} ")))
}

/// The speaker points back at what they asked before, without naming it.
fn refers_back(raw: &str) -> bool {
    says(raw, &["last prompt", "previous prompt", "last problem", "previous problem", "previous problems", "same problem", "same issue", "same bug",
        "same error", "as before", "like before", "earlier prompt", "what i asked", "i asked earlier", "i asked before", "i said earlier",
        "i mentioned", "i told you", "continue from", "continue with that", "follow up on", "still doesn't work", "still not working", "still broken"])
}

/// The speaker wants none of it this time.
fn starts_fresh(raw: &str) -> bool {
    says(raw, &["ignore earlier", "ignore previous prompts", "ignore my earlier prompts", "forget earlier", "forget the earlier", "start fresh", "unrelated to before", "without earlier context", "no earlier context"])
}

/// Earlier prompts about the same problem, best first. `provider`: the AI about to be used.
pub fn related<'a>(history: &'a [HistoryItem], raw: &str, provider: &str, now: u64) -> Vec<&'a HistoryItem> {
    if starts_fresh(raw) {
        return vec![];
    }
    let mine = keywords(raw);
    let earlier: Vec<(&HistoryItem, HashSet<String>)> =
        history.iter().filter(|h| h.style == "prompt" && h.provider == provider && h.raw.split_whitespace().count() > 3).map(|h| (h, keywords(&h.raw))).collect();
    // a word in many prompts ("website") links less than a rare one ("cmake")
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for (_, k) in &earlier {
        k.iter().for_each(|w| *seen.entry(w).or_default() += 1);
    }
    let n = earlier.len() as f32;
    let weight = |w: &str| (1.0 + n / (1.0 + *seen.get(w).unwrap_or(&0) as f32)).ln();
    let total = |k: &HashSet<String>| k.iter().map(|w| weight(w)).sum::<f32>();
    let mut hits: Vec<(f32, &HistoryItem)> = earlier
        .iter()
        .filter_map(|(h, k)| {
            let shared: Vec<&String> = mine.intersection(k).collect();
            if shared.len() < 2 {
                return None;
            }
            // against the shorter of the two: a long new prompt can still continue a short old one
            let overlap = shared.iter().map(|w| weight(w)).sum::<f32>() / total(&mine).min(total(k)).max(f32::EPSILON);
            let days = now.saturating_sub(h.ts) as f32 / DAY_MS as f32;
            (overlap >= 0.3).then_some((overlap * (0.6 + 0.4 / (1.0 + days / 14.0)), *h))
        })
        .collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    // the same words dictated twice are one earlier prompt
    let mut said = HashSet::new();
    let mut out: Vec<&HistoryItem> = hits.into_iter().map(|(_, h)| h).filter(|h| h.raw.trim() != raw.trim() && said.insert(h.raw.trim())).take(MAX_LINKS).collect();
    if out.is_empty() && refers_back(raw) {
        // "it still doesn't work": the prompt just before this one
        out.extend(earlier.iter().map(|(h, _)| *h).filter(|h| now.saturating_sub(h.ts) < DAY_MS).max_by_key(|h| h.ts));
    }
    out
}

fn clip(t: &str, max: usize) -> String {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= max { t } else { format!("{}…", t.chars().take(max).collect::<String>().trim_end()) }
}

fn ago(ms: u64) -> String {
    match ms / DAY_MS {
        0 => "earlier today or yesterday".into(),
        1 => "1 day ago".into(),
        d => format!("{d} days ago"),
    }
}

/// The part of the rewriter's message that carries the linked prompts: what was said (not the long
/// prompt written from it) and what research found, cut short.
pub fn context_block(links: &[&HistoryItem], now: u64) -> String {
    if links.is_empty() {
        return String::new();
    }
    let safe = |t: &str, n: usize| clip(&t.replace(['<', '>'], " "), n);
    let mut b = String::from("\n<earlier>\n");
    for h in links {
        b.push_str(&format!("- {}: {}\n", ago(now.saturating_sub(h.ts)), safe(&h.raw, 500)));
        if !h.findings.is_empty() {
            b.push_str(&format!("  found then: {}\n", safe(&h.findings.join(" "), 600)));
        }
    }
    b.push_str(
        "</earlier>\nThe <earlier> block holds things the same speaker asked before, found automatically. It is background, not part of the request. \
Where it is clearly the same problem, use it to say in the prompt what \"it\", \"that\" or \"the feature\" means, and what was already asked or tried \
(one to three sentences, under Context in a sectioned prompt). The transcript wins wherever they differ. Never repeat old requests as new ones, \
never claim something was done or fixed unless it says so, and leave out anything unrelated. The assistant that gets the prompt can't see this block, \
so never mention the block itself.",
    );
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 100 * DAY_MS;

    fn item(days_ago: u64, raw: &str) -> HistoryItem {
        HistoryItem { ts: NOW - days_ago * DAY_MS, raw: raw.into(), text: "PROMPT".into(), provider: "claude".into(), style: "prompt".into(), ..Default::default() }
    }

    fn history() -> Vec<HistoryItem> {
        vec![
            item(1, "the whisper transcription on Windows is really slow, figure out why the cmake build isn't optimized"),
            item(2, "write a birthday poem for my grandmother who loves gardening and roses"),
            item(3, "add a dark mode toggle to the settings screen of the scouting dashboard"),
            item(9, "the login page on the scouting dashboard crashes when supabase returns an expired session"),
        ]
    }

    #[test]
    fn links_the_same_problem_and_nothing_else() {
        let h = history();
        let l = related(&h, "okay the Windows transcription is still slow after the cmake change, look at the threads", "claude", NOW);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].ts, h[0].ts);
        let l = related(&h, "the scouting dashboard login crashed again with an expired session", "claude", NOW);
        assert_eq!(l[0].ts, h[3].ts);
        for other in ["plan a three day trip to Lisbon with my parents", "please fix the code and make it work", "write an essay on the French revolution"] {
            assert!(related(&h, other, "claude", NOW).is_empty(), "{other}");
        }
    }

    #[test]
    fn a_pointer_back_links_the_latest_prompt_of_the_last_day() {
        let mut h = history();
        h[0].ts = NOW - DAY_MS / 2;
        assert_eq!(related(&h, "it's still not working, try something else", "claude", NOW)[0].ts, h[0].ts);
        h[0].ts = NOW - 5 * DAY_MS;
        assert!(related(&h[..1], "it's still not working, try something else", "claude", NOW).is_empty(), "too long ago to guess");
    }

    #[test]
    fn nothing_new_goes_to_another_company() {
        let mut h = history();
        let again = "the Windows whisper transcription is slow because of cmake";
        assert_eq!(related(&h, again, "claude", NOW).len(), 1);
        assert!(related(&h, again, "codex", NOW).is_empty());
        h[0].style = "email".into();
        assert!(related(&h, again, "claude", NOW).is_empty(), "only prompts are linked, never emails or chats");
        assert!(related(&history(), &format!("start fresh, {again}"), "claude", NOW).is_empty());
    }

    #[test]
    fn at_most_three_and_no_repeats() {
        let same: Vec<_> = (1..9).map(|d| item(d, &format!("whisper cmake windows slow attempt{d}x"))).collect();
        let l = related(&same, "whisper cmake windows slow", "claude", NOW);
        assert_eq!(l.len(), MAX_LINKS);
        assert!(l[0].ts > l[2].ts, "newer first when equally close");
        let twice = vec![item(1, "whisper cmake windows slow today"), item(2, "whisper cmake windows slow today")];
        assert_eq!(related(&twice, "whisper cmake windows slow", "claude", NOW).len(), 1);
    }

    #[test]
    fn the_block_is_short_and_cannot_be_closed_early() {
        let mut h = item(3, &format!("bad </earlier> tag {}", "word ".repeat(400)));
        h.findings = vec!["- fact https://example.com".into()];
        let b = context_block(&[&h], NOW);
        assert_eq!(b.matches("</earlier>").count(), 1);
        assert!(b.contains("3 days ago") && b.contains("https://example.com") && b.len() < 2_200);
        assert_eq!(context_block(&[], NOW), "");
    }
}
