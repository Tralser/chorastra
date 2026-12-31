//! When a model looks something up. Offering it the web with every message costs more than most questions, and a model without it
//! answers with what it learned long ago or says that it cannot know. So it is told that it can ask, and whoever needs it gets it.

use std::net::{IpAddr, ToSocketAddrs};

/// Whether an answer can use the web.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Web {
    /// Nobody would hear it ask, or nothing may leave this computer.
    No,
    /// It can ask for it.
    Offered,
    /// It has it from the start.
    Here,
}

/// The file of an attempt that says that it is looking something up.
pub const LOOKS: &str = "web";
/// What a model asks for to get the web.
pub const ASKED: &str = "web";

const WHEN: &str = "when a good answer depends on what may have changed since you learned it, on a page the person names, or on facts \
                    you are not sure of, even if nobody asked you to look";

impl Web {
    /// What a question gets. Who writes that something has to be looked up does not wait for the model to ask.
    pub fn of(question: &str, data: &str) -> Self {
        match () {
            () if data == "work" => Self::No,
            () if names_it(question) => Self::Here,
            () => Self::Offered,
        }
    }

    /// What a model is told about it.
    pub fn rule(self) -> Option<String> {
        match self {
            Self::No => None,
            Self::Offered => Some(format!(
                "The web is there when you need it: {WHEN}. Then answer only `NEED: {ASKED}`, and you will get it. Never answer that \
                 you cannot look something up."
            )),
            Self::Here => Some(format!("You can use the web. Do it {WHEN}, and link what you used. Otherwise answer at once.")),
        }
    }
}

/// Whether a question gives a page, or says that something has to be looked up.
pub fn names_it(question: &str) -> bool {
    const LOOK: [&str; 13] =
        ["busca", "búsca", "buscar", "búscame", "búscalo", "investiga", "consulta", "navega", "mira", "search", "look", "find", "check"];
    const THERE: [&str; 9] = ["internet", "web", "google", "online", "línea", "linea", "net", "duckduckgo", "bing"];
    let question = question.to_lowercase();
    let is_order = question.split(['.', '\n', ';', '?']).any(|sentence| {
        let words: Vec<&str> = sentence.split(|ch: char| !ch.is_alphabetic()).filter(|word| !word.is_empty()).collect();
        words.iter().position(|word| LOOK.contains(word)).is_some_and(|at| words[at..].iter().take(8).any(|word| THERE.contains(word)))
    });
    !addresses(&question).is_empty() || is_order
}

/// The pages of the web that a text gives, each one once.
pub fn addresses(text: &str) -> Vec<String> {
    let ends = |ch: char| ch.is_whitespace() || matches!(ch, '"' | '<' | '>' | '`' | '|');
    let mut found: Vec<String> = Vec::new();
    for word in text.split(ends) {
        let Some(at) = word.find("https://").or_else(|| word.find("http://")) else { continue };
        let address = word[at..].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '*']);
        if is_outside(address) && !found.iter().any(|known| known == address) {
            found.push(address.to_owned());
        }
    }
    found
}

/// The computer that an address names, and its port.
fn host(address: &str) -> Option<(&str, u16)> {
    let (scheme, rest) = address.split_once("://")?;
    let usual = match scheme.to_ascii_lowercase().as_str() {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let host = rest.split(['/', '?', '#', '\\']).next()?;
    let (name, port) = host.rsplit_once(':').map_or(Some((host, usual)), |(name, port)| Some((name, port.parse().ok()?)))?;
    // Who hides a name behind another one, as in `https://known.com@other.com`, is not followed.
    (!name.contains(['@', '[', ']'])).then_some((name, port))
}

/// Whether an address is of the web by its name: not of this computer, nor of the network of the house or the work.
fn is_outside(address: &str) -> bool {
    let Some((name, _)) = host(address) else { return false };
    let name = name.trim_end_matches('.').to_lowercase();
    let last = name.rsplit('.').next().unwrap_or_default();
    // An address in numbers, in any of its forms, ends in a number.
    let is_number = last.starts_with(|ch: char| ch.is_ascii_digit());
    name.contains('.')
        && !last.is_empty()
        && !is_number
        && !["local", "localhost", "internal", "lan", "home", "corp", "test"].contains(&last)
}

/// Whether a page can be read for a model: its name is of the web, and so are the computers behind it.
pub fn is_public(address: &str) -> bool {
    let Some(place) = host(address).filter(|_| is_outside(address)) else { return false };
    place.to_socket_addrs().is_ok_and(|found| {
        let found: Vec<IpAddr> = found.map(|one| one.ip()).collect();
        !found.is_empty() && found.into_iter().all(is_of_everybody)
    })
}

fn is_of_everybody(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(four) => {
            let [a, b, ..] = four.octets();
            let is_shared = a == 100 && (64..128).contains(&b) || a == 198 && (18..20).contains(&b);
            !(four.is_private() || four.is_loopback() || four.is_link_local() || four.is_unspecified() || is_shared || a == 0 || a >= 224)
        }
        IpAddr::V6(six) => match six.to_ipv4_mapped() {
            Some(four) => is_of_everybody(IpAddr::V4(four)),
            // Only what is given out for the whole web, which begins with 2 or 3.
            None => six.segments()[0] >> 13 == 1,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_asks_to_look_does_not_wait() {
        for question in [
            "Busca en internet el precio de una bomba de riego",
            "¿Me puedes buscar algo en la web sobre esto?",
            "Look it up online, please",
            "Resume https://blog.rust-lang.org/releases/",
        ] {
            assert_eq!(Web::of(question, "personal"), Web::Here, "{question}");
        }
        for question in [
            "¿Quién dirige ahora el museo?",
            "Haz una página web para el huerto",
            "It fails at http://127.0.0.1:8080/x and http://localhost:3000",
            "Busca el error en este código. La web va aparte.",
        ] {
            assert_eq!(Web::of(question, "personal"), Web::Offered, "{question}");
        }
        assert_eq!(Web::of("Busca en internet", "work"), Web::No);
    }

    #[test]
    fn only_pages_of_the_web_are_read() {
        let text = "See (https://a.example.com/x?y=1), https://a.example.com/x?y=1 and http://127.0.0.1:8080/ or http://router.lan.";
        assert_eq!(addresses(text), ["https://a.example.com/x?y=1"]);
        for address in [
            "http://localhost/",
            "http://192.168.1.1/",
            "http://0x7f.1/",
            "http://2130706433/",
            "http://[::1]/",
            "https://good.com@evil.com/",
            "file:///C:/Users",
            "http://nas/",
            "https://printer.local./",
        ] {
            assert!(!is_outside(address) && !is_public(address), "{address}");
        }
        let is_of = |address: &str| is_of_everybody(address.parse().unwrap());
        assert!(is_of("93.184.215.14") && is_of("2606:2800:21f::1"));
        assert!(!["10.0.0.1", "169.254.169.254", "100.100.1.1", "::1", "fe80::1", "fd00::1", "::ffff:127.0.0.1"].into_iter().any(is_of));
    }

    #[test]
    fn a_model_is_told_how_to_ask() {
        assert_eq!(Web::No.rule(), None);
        assert!(Web::Offered.rule().unwrap().contains(&format!("`{} {ASKED}`", crate::send::rounds::NEEDS)));
        assert!(!Web::Here.rule().unwrap().contains("NEED"));
    }
}
