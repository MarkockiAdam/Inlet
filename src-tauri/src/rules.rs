//! Important vs Other. Plain rules, no AI.
//! Order: your own choice per sender > someone you've emailed > bulk-mail signals > Important.

pub struct Signals<'a> {
    pub from: &'a str,
    pub has_list_header: bool,      // List-Unsubscribe or List-Id
    pub precedence: Option<&'a str>, // Precedence: bulk / list / junk
    pub auto_submitted: Option<&'a str>,
    pub known_contact: bool,         // you've sent mail to this address
}

const ROBOT_WORDS: &[&str] = &[
    "noreply", "no-reply", "donotreply", "do-not-reply", "notification", "notifications",
    "newsletter", "mailer-daemon", "marketing", "promo", "offers", "deals", "updates",
];

/// Returns "needs" (Important) or "other".
/// `override_box` is the user's saved choice for this sender, if any.
pub fn classify(s: &Signals, override_box: Option<&str>) -> &'static str {
    if let Some(b) = override_box {
        return if b == "other" { "other" } else { "needs" };
    }
    if s.known_contact {
        return "needs";
    }
    if s.has_list_header {
        return "other";
    }
    if let Some(p) = s.precedence {
        let p = p.trim().to_ascii_lowercase();
        if p == "bulk" || p == "list" || p == "junk" {
            return "other";
        }
    }
    if let Some(a) = s.auto_submitted {
        if !a.trim().eq_ignore_ascii_case("no") {
            return "other";
        }
    }
    let local = s.from.split('@').next().unwrap_or("").to_ascii_lowercase();
    if ROBOT_WORDS.iter().any(|w| local.contains(w)) {
        return "other";
    }
    "needs"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(from: &str) -> Signals<'_> {
        Signals { from, has_list_header: false, precedence: None, auto_submitted: None, known_contact: false }
    }

    #[test]
    fn person_is_important() {
        assert_eq!(classify(&sig("anna@example.com"), None), "needs");
    }

    #[test]
    fn newsletter_header_is_other() {
        let mut s = sig("anna@example.com");
        s.has_list_header = true;
        assert_eq!(classify(&s, None), "other");
    }

    #[test]
    fn bulk_and_robots_are_other() {
        let mut s = sig("anna@example.com");
        s.precedence = Some(" Bulk ");
        assert_eq!(classify(&s, None), "other");
        assert_eq!(classify(&sig("no-reply@shop.com"), None), "other");
        assert_eq!(classify(&sig("Notifications@github.com"), None), "other");
        let mut a = sig("bot@x.com");
        a.auto_submitted = Some("auto-generated");
        assert_eq!(classify(&a, None), "other");
    }

    #[test]
    fn people_you_emailed_beat_list_headers() {
        let mut s = sig("anna@example.com");
        s.has_list_header = true;
        s.known_contact = true;
        assert_eq!(classify(&s, None), "needs");
    }

    #[test]
    fn user_choice_wins() {
        assert_eq!(classify(&sig("no-reply@bank.com"), Some("needs")), "needs");
        assert_eq!(classify(&sig("anna@example.com"), Some("other")), "other");
    }
}
