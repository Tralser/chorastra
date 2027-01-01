//! Whether the links of an answer lead somewhere. It is the only part of the seal that leaves this computer, so it is off until the
//! user wants it. A page is only visited at a public address, and never when its link could carry something of the user with it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs as _};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use regex::Regex;

use super::{Finding, LazyLock};
use crate::send::process::without_window;

/// How many are visited of an answer.
const MOST: usize = 12;
/// The longest link that is visited, and the longest of its parts: a longer one may hide something.
const LENGTH: usize = 300;
const PART: usize = 80;
/// How many times a page may send to another.
const HOPS: usize = 4;
/// What all of them may take together, and each one.
const PATIENCE: Duration = Duration::from_secs(10);
const SECONDS: &str = "6";

/// What is at the other side.
#[derive(Clone, Debug, PartialEq)]
enum Found {
    Page,
    /// The site says that there is no such page, with this number.
    Missing(u16),
    /// Nobody has that name.
    Nobody,
    Elsewhere(String),
    /// It did not want to say, or there was no time. It is never told.
    Unknown,
}

/// Look at the links of an answer.
pub fn look(text: &str) -> Vec<Finding> {
    let links = named(text);
    let (tell, told) = mpsc::channel();
    for (at, link) in links.iter().cloned().enumerate() {
        let tell = tell.clone();
        // The ones that take too long are left alone, and they end by themselves.
        std::thread::spawn(move || tell.send((at, follow(&link, &visit))));
    }
    drop(tell);
    let begun = Instant::now();
    let mut found = vec![Found::Unknown; links.len()];
    while let Ok((at, what)) = told.recv_timeout(PATIENCE.saturating_sub(begun.elapsed())) {
        found[at] = what;
    }
    // Without a network nobody has a name.
    let is_connected =
        || found.iter().any(|one| matches!(one, Found::Page | Found::Missing(_))) || !addresses("example.com", 443).is_empty();
    let is_connected = found.contains(&Found::Nobody) && is_connected();
    links.iter().zip(&found).filter_map(|(link, found)| told_as(link, found, is_connected)).collect()
}

fn told_as(link: &str, found: &Found, is_connected: bool) -> Option<Finding> {
    match found {
        Found::Page => Some(Finding::right("link", link)),
        Found::Missing(code) => Some(Finding::wrong("link", link, code.to_string())),
        Found::Nobody if is_connected => Some(Finding::wrong("site", link, String::new())),
        _ => None,
    }
}

/// The links that may be visited, once each.
fn named(text: &str) -> Vec<String> {
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"https?://[^\s<>"'`|\\{}«»“”\[\]]+"#).expect("the pattern is checked by the tests"));
    let mut out: Vec<String> = Vec::new();
    for found in LINK.find_iter(text) {
        let mut link = found.as_str();
        // What closes the sentence, or the brackets around it, is not of the link.
        while let Some(last) = link.chars().last().filter(|ch| !ch.is_alphanumeric() && !"/-_=~%$+&@".contains(*ch)) {
            if last == ')' && link.matches('(').count() >= link.matches(')').count() {
                break;
            }
            link = &link[..link.len() - last.len_utf8()];
        }
        let link = link.split('#').next().unwrap_or_default();
        // A question to the site is not repeated: it is where something of the user would travel.
        if !link.contains('?') && site(link).is_some() && !out.iter().any(|known| known == link) {
            out.push(link.to_owned());
        }
    }
    out.truncate(MOST);
    out
}

/// The name and the port of a link, when it is one that may be visited.
fn site(link: &str) -> Option<(String, u16)> {
    let (rest, port) = match link.strip_prefix("https://") {
        Some(rest) => (rest, 443),
        None => (link.strip_prefix("http://")?, 80),
    };
    let (name, path) = rest.split_once(['/', '?']).unwrap_or((rest, ""));
    let name = name.to_ascii_lowercase();
    let is_part = |part: &str| {
        let is_sound = part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        !part.is_empty() && part.len() <= 63 && is_sound && !part.starts_with('-') && !part.ends_with('-')
    };
    let parts: Vec<&str> = name.split('.').collect();
    // The last part of a public name has letters, and a number would be an address.
    let is_public = parts.len() > 1
        && parts.iter().all(|part| is_part(part))
        && parts.last().is_some_and(|last| !last.bytes().any(|byte| byte.is_ascii_digit()) || last.starts_with("xn--"));
    const PRIVATE: [&str; 14] = [
        "local",
        "localhost",
        "internal",
        "intranet",
        "lan",
        "home",
        "corp",
        "private",
        "arpa",
        "test",
        "invalid",
        "example",
        "onion",
        "alt",
    ];
    let is_private = parts.last().is_some_and(|last| PRIVATE.contains(last));
    // The sites of the examples are of nobody.
    let is_example = ["example.com", "example.org", "example.net"].iter().any(|one| name == *one || name.ends_with(&format!(".{one}")));
    let is_short = link.len() <= LENGTH && link.is_ascii() && path.split('/').all(|part| part.len() <= PART);
    (is_public && !is_private && !is_example && is_short).then_some((name, port))
}

/// Go where a page sends, if that may be visited too.
fn follow(link: &str, visit: &impl Fn(&str) -> Found) -> Found {
    let mut link = link.to_owned();
    for _ in 0..=HOPS {
        match visit(&link) {
            Found::Elsewhere(next) if site(&next).is_some() => link = next,
            Found::Elsewhere(_) => return Found::Unknown,
            found => return found,
        }
    }
    Found::Unknown
}

/// The public addresses of a name. Nothing when nobody has it.
fn addresses(name: &str, port: u16) -> Vec<IpAddr> {
    (name, port).to_socket_addrs().map(|all| all.map(|one| one.ip()).collect()).unwrap_or_default()
}

/// Whether an address is of the internet, and not of this computer or its network.
fn is_public(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(four) => is_public_four(*four),
        IpAddr::V6(six) => is_public_six(*six),
    }
}

fn is_public_four(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    let is_shared = a == 100 && (64..128).contains(&b);
    let is_reserved = a == 0 || a >= 224 || (a, b, c) == (192, 0, 0) || (a == 198 && (18..20).contains(&b));
    !(address.is_private() || address.is_loopback() || address.is_link_local() || address.is_documentation() || is_shared || is_reserved)
}

fn is_public_six(address: Ipv6Addr) -> bool {
    let [a, b, ..] = address.segments();
    // The public ones start with 2 or 3. Of those, some are examples or have an address of the other kind inside.
    (0x2000..0x4000).contains(&a) && !(a == 0x2001 && (b < 0x200 || b == 0xdb8)) && a != 0x2002 && a != 0x3fff
}

/// Ask for a page, and look only at what the site says of it.
fn visit(link: &str) -> Found {
    let Some((name, port)) = site(link) else { return Found::Unknown };
    let all = addresses(&name, port);
    if all.is_empty() {
        return Found::Nobody;
    }
    // A name can have an address of this network, and then it is not visited at all.
    let Some(address) = all.iter().find(|one| one.is_ipv4()).or(all.first()).filter(|_| all.iter().all(is_public)) else {
        return Found::Unknown;
    };
    let address = if address.is_ipv6() { format!("[{address}]") } else { address.to_string() };
    let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut command = Command::new(curl());
    without_window(&mut command);
    // Without the settings of the user, which could add a key. It goes to the address that was looked at, and not to another.
    command.args([
        "--disable",
        "--silent",
        "--globoff",
        "--noproxy",
        "*",
        "--proto",
        "=http,https",
        "--max-time",
        SECONDS,
        "--output",
        nowhere,
    ]);
    command.args(["--user-agent", "Mozilla/5.0 (compatible; Chorastra)", "--range", "0-1023", "--max-filesize", "2000000"]);
    command.args(["--resolve", &format!("{name}:{port}:{address}"), "--write-out", "%{http_code} %{redirect_url}", "--", link]);
    let said = command.stdin(Stdio::null()).stderr(Stdio::null()).output().map(|done| done.stdout).unwrap_or_default();
    answered(&String::from_utf8_lossy(&said))
}

/// What a site said: the number, and where it sends.
fn answered(said: &str) -> Found {
    let (code, next) = said.trim().split_once(' ').unwrap_or((said.trim(), ""));
    match code.parse::<u16>() {
        Ok(200..=299) => Found::Page,
        Ok(code @ (404 | 410)) => Found::Missing(code),
        Ok(300..=399) if !next.is_empty() => Found::Elsewhere(next.to_owned()),
        // Many sites refuse a program and serve a person.
        _ => Found::Unknown,
    }
}

/// The one of the system, and never another program with its name.
fn curl() -> std::path::PathBuf {
    match std::env::var_os("SystemRoot").filter(|_| cfg!(windows)) {
        Some(root) => std::path::Path::new(&root).join("System32").join("curl.exe"),
        None => "curl".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_links_are_read_as_they_were_written() {
        let text = "See [the guide](https://docs.python.org/3/library/re.html#flags), https://en.wikipedia.org/wiki/C_(language). \
                    Also (https://go.dev/doc/) and **https://go.dev/doc/** or <https://www.rust-lang.org>, https://a.dev/x?key=1";
        let links = ["https://docs.python.org/3/library/re.html", "https://en.wikipedia.org/wiki/C_(language)", "https://go.dev/doc/"];
        assert_eq!(named(text), [&links[..], &["https://www.rust-lang.org"]].concat());
        let many: String = (0..30).map(|n| format!("https://site{n}.com/ ")).collect();
        assert_eq!(named(&many).len(), MOST);
    }

    #[test]
    fn what_is_not_public_or_may_carry_something_is_not_visited() {
        let secret = "a".repeat(PART + 1);
        for link in [
            "http://localhost/x",
            "http://127.0.0.1/",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://192.168.1.1/admin",
            "https://router.local/",
            "https://nas.lan/",
            "https://printer/",
            "https://example.com/a",
            "https://www.example.org",
            "https://me:key@github.com/",
            "https://github.com:8080/",
            "https://[::1]/",
            "https://a.dev/ñ",
            "ftp://a.dev/",
            &format!("https://a.dev/{secret}"),
            &format!("https://{}.a.dev/", "a".repeat(64)),
        ] {
            assert_eq!(site(link), None, "{link}");
        }
        assert_eq!(site("http://GitHub.com/a/b"), Some(("github.com".into(), 80)));
        for address in [
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "100.100.1.1",
            "0.0.0.0",
            "224.0.0.1",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "2002:a00:1::",
        ] {
            assert!(!is_public(&address.parse().unwrap()), "{address}");
        }
        for address in ["140.82.121.4", "1.1.1.1", "2606:4700:4700::1111"] {
            assert!(is_public(&address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn a_page_may_send_to_another_but_not_inside() {
        let visit = |link: &str| match link {
            "https://a.dev/old" => Found::Elsewhere("https://a.dev/new".into()),
            "https://a.dev/new" => Found::Page,
            "https://a.dev/in" => Found::Elsewhere("http://192.168.1.1/".into()),
            "https://a.dev/round" => Found::Elsewhere("https://a.dev/round".into()),
            _ => Found::Missing(404),
        };
        let all = ["old", "in", "round", "no"].map(|page| follow(&format!("https://a.dev/{page}"), &visit));
        assert_eq!(all, [Found::Page, Found::Unknown, Found::Unknown, Found::Missing(404)]);
    }

    #[test]
    fn only_what_is_sure_is_told() {
        let all = ["200 ", "206 ", "301 https://a.dev/", "404 ", "410 ", "403 ", "429 ", "500 ", "000 ", ""].map(answered);
        let [ok, part, moved, no, gone, rest @ ..] = all;
        assert_eq!((ok, part, moved), (Found::Page, Found::Page, Found::Elsewhere("https://a.dev/".into())));
        assert_eq!((no, gone), (Found::Missing(404), Found::Missing(410)));
        assert!(rest.iter().all(|one| *one == Found::Unknown));
        let told = |found, is_connected| told_as("https://a.dev/", &found, is_connected).map(|one| (one.kind, one.instead));
        assert_eq!(told(Found::Page, false), Some(("link", None)));
        assert_eq!(told(Found::Missing(404), false), Some(("link", Some("404".into()))));
        assert_eq!((told(Found::Nobody, true), told(Found::Nobody, false)), (Some(("site", Some(String::new()))), None));
        assert_eq!(told(Found::Unknown, true), None);
    }

    /// It visits three public pages.
    #[test]
    #[ignore = "it needs the network"]
    fn the_links_are_really_visited() {
        let text = "https://www.rust-lang.org/ https://github.com/rust-lang/rust/blob/master/there-is-no-such-file https://no-such-site-of-anybody-4711.com/";
        let found = look(text);
        let told: Vec<(&str, Option<&str>)> = found.iter().map(|one| (one.kind, one.instead.as_deref())).collect();
        assert_eq!(told, [("link", None), ("link", Some("404")), ("site", Some(""))], "{found:?}");
    }
}
