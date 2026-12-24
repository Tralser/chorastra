//! Why a client did not answer, told from what it wrote.

use std::sync::LazyLock;

use regex::Regex;

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("the patterns are checked by the tests")
}

static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)\b429\b|rate.?limit|usage.?limit|quota|too many requests|limit (?:reached|exceeded)|resource.?exhausted")
});
static NO_PLAN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)usage_not_included|to use codex with your chatgpt plan|not included in your (?:current )?plan",
        r"|does not have access to claude|no active subscription|subscription (?:has )?(?:expired|ended)"
    ))
});
static SIGNED_OUT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)not logged in|not signed in|please run /login|401 unauthorized|authentication required",
        r"|(?:access|refresh)[ _]token (?:has |was |could not be )?(?:expired|invalid|revoked|refreshed)"
    ))
});
static REFUSAL: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)\b(?:content[ _-]policy|policy[ _-]violation|usage[ _-]policy|safety[ _-]filter|prohibited[ _-]content|content[ _-]filter",
        r"|blocked by (?:our |the )?safety|moderation[ _-](?:block|flag)",
        r"|violat(?:es|ed|ing) (?:our |the )?(?:usage |content )?(?:policy|policies|terms|guidelines)|request (?:was )?refused",
        r"|refused (?:due to|by) (?:policy|safety)|cannot (?:assist|help|fulfill) (?:with )?(?:this|that) request due to)\b",
        r#"|finish_reason["']?\s*[:=]\s*["']?SAFETY"#
    ))
});

pub fn is_refusal(text: &str) -> bool {
    REFUSAL.is_match(text)
}

pub fn is_without_plan(text: &str) -> bool {
    NO_PLAN.is_match(text)
}

pub fn is_limit(text: &str) -> bool {
    LIMIT.is_match(text)
}

pub fn class(text: &str) -> &'static str {
    if is_refusal(text) {
        "policy_refusal"
    } else if is_without_plan(text) {
        "no_plan"
    } else if is_limit(text) {
        "rate_limited"
    } else if SIGNED_OUT.is_match(text) {
        "auth"
    } else {
        "provider_error"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_failure_has_its_reason() {
        for (text, expected) in [
            ("HTTP 429: slow down", "rate_limited"),
            ("error 4290", "provider_error"),
            ("RESOURCE_EXHAUSTED", "rate_limited"),
            ("Request refused due to usage policy violation, quota", "policy_refusal"),
            ("{\"finish_reason\": \"SAFETY\"}", "policy_refusal"),
            ("Your subscription has expired", "no_plan"),
            ("Please run /login", "auth"),
            ("access token could not be refreshed", "auth"),
            ("", "provider_error"),
        ] {
            assert_eq!(class(text), expected, "{text}");
        }
    }
}
