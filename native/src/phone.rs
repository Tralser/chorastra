//! Chorastra from the user's own phone. Nobody else is in between: the phone calls this computer in the same network, or from
//! outside through a private one like Tailscale. Until the user connects a phone, nothing listens.
//!
//! A phone can see the chats, ask in them and stop what it sees working. It cannot read files, change the settings, set agents to
//! work or run anything.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acts::{self, Question, Reply};
use crate::channel::{Channel, Key, Name};
use crate::config;
use crate::data::{Chat, Far, State, Steps, Turn};
use crate::messages::Texts;
use crate::score::name_of;
use crate::server::socket::random;
use crate::text::first;

/// Where it listens: every network of the computer, and only the computer itself while it is tested.
const EAR: Ipv4Addr = if cfg!(test) { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
const FILE: &str = "phones.json";
/// How long the code to connect a phone can be used.
const OPEN: Duration = Duration::from_secs(180);
const PHONES_MAX: usize = 8;
const CALLS_MAX: usize = 8;
/// What a phone gets of a chat, and the longest message that it can send.
const TURNS: usize = 30;
const SAID_MAX: usize = 60_000;
const ASKED_MAX: usize = 20_000;
/// The last questions that arrived, so that one that is sent again because the answer was lost does not go out twice.
const REMEMBERED: usize = 32;

#[derive(Clone)]
pub struct Phone {
    key: Key,
    pub name: String,
    pub since: f64,
    pub last: f64,
}

impl Phone {
    pub fn id(&self) -> Name {
        self.key.name()
    }
}

/// The code that a phone reads from the screen.
#[derive(Clone)]
pub struct Invite {
    pub link: String,
    key: Key,
    until: Instant,
}

impl Invite {
    pub fn left(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }
}

#[derive(Default)]
struct Known {
    phones: Vec<Phone>,
    invite: Option<Invite>,
    /// The same one every time, so that the phones find it.
    port: u16,
    is_listening: bool,
    trouble: Option<String>,
    asked: Vec<(String, Value)>,
}

pub struct Phones {
    far: Far,
    known: Mutex<Known>,
    calls: AtomicUsize,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Phones {
    /// Listen if there is a phone that may call.
    pub fn start(far: Far, wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let (phones, port) = read(&far.home.join(FILE));
        let known = Mutex::new(Known { phones, port, ..Known::default() });
        let own = Arc::new(Self { far, known, calls: AtomicUsize::new(0), wake: Box::new(wake) });
        if !own.known().phones.is_empty() {
            own.listen();
        }
        own
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn list(&self) -> Vec<Phone> {
        self.known().phones.clone()
    }

    pub fn trouble(&self) -> Option<String> {
        self.known().trouble.clone()
    }

    /// The code that is on the screen, while it serves.
    pub fn invite(&self) -> Option<Invite> {
        self.known().invite.clone().filter(|invite| !invite.left().is_zero())
    }

    /// Make a code to connect one phone.
    pub fn open(self: &Arc<Self>) {
        self.listen();
        let mut known = self.known();
        if !known.is_listening {
            return;
        }
        let mut secret = [0; 16];
        let addresses = addresses();
        known.trouble = if addresses.is_empty() {
            Some(self.texts().get("phone_no_network").to_owned())
        } else if known.phones.len() >= PHONES_MAX {
            Some(self.texts().get("phone_too_many").to_owned())
        } else {
            random(&mut secret).err().map(|error| error.to_string())
        };
        if known.trouble.is_none() {
            let link = link(&addresses, known.port, &secret);
            known.invite = Some(Invite { link, key: Key::of(&secret), until: Instant::now() + OPEN });
            let own = Arc::clone(self);
            std::thread::spawn(move || {
                std::thread::sleep(OPEN);
                own.rest();
            });
        }
    }

    pub fn close(&self) {
        self.known().invite = None;
        self.rest();
    }

    /// A phone that is taken away cannot call again, and what it was doing ends at its next word.
    pub fn forget(&self, id: &Name) {
        let mut known = self.known();
        known.phones.retain(|phone| phone.id() != *id);
        let written = write(&self.far.home.join(FILE), &known);
        known.trouble = written.err().map(|error| error.to_string());
        drop(known);
        self.rest();
    }

    fn texts(&self) -> &'static Texts {
        Texts::of(config::language(&self.far.home))
    }

    fn is_wanted(&self) -> bool {
        let known = self.known();
        !known.phones.is_empty() || known.invite.as_ref().is_some_and(|invite| !invite.left().is_zero())
    }

    /// Stop listening when nobody can call.
    fn rest(&self) {
        // Only one of these at a time: whoever asks twice in a line waits for itself.
        let Known { port, is_listening, .. } = *self.known();
        if is_listening && !self.is_wanted() {
            let own = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            let _ = TcpStream::connect_timeout(&own, Duration::from_secs(1)); // so that it sees that it has to end
        }
    }

    fn listen(self: &Arc<Self>) {
        let mut known = self.known();
        if known.is_listening {
            return;
        }
        // Another program may have the port that the phones know. Then they have to be connected again.
        let bound = TcpListener::bind((EAR, known.port))
            .or_else(|error| if known.phones.is_empty() { TcpListener::bind((EAR, 0)) } else { Err(error) });
        let listener = match bound.and_then(|listener| Ok((listener.local_addr()?.port(), listener))) {
            Ok((port, listener)) => {
                (known.port, known.is_listening, known.trouble) = (port, true, None);
                listener
            }
            Err(error) => {
                known.trouble = Some(self.texts().with("phone_cannot_listen", &[("why", &error.to_string())]));
                return;
            }
        };
        drop(known);
        let own = Arc::clone(self);
        std::thread::spawn(move || own.hear(listener));
    }

    fn hear(self: &Arc<Self>, listener: TcpListener) {
        for call in listener.incoming() {
            if !self.is_wanted() {
                break;
            }
            let Ok(call) = call else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            let is_near = call.peer_addr().is_ok_and(|from| is_own_network(from.ip()));
            if !is_near || self.calls.load(Ordering::Relaxed) >= CALLS_MAX {
                continue; // dropping it ends the call
            }
            self.calls.fetch_add(1, Ordering::Relaxed);
            let own = Arc::clone(self);
            std::thread::spawn(move || {
                let _ = own.attend(call); // a call that ends badly just ends
                own.calls.fetch_sub(1, Ordering::Relaxed);
            });
        }
        drop(listener);
        self.known().is_listening = false;
        // Somebody may have asked for a code while it was ending.
        if self.is_wanted() {
            self.listen();
        }
    }

    fn key_of(&self, name: &Name) -> Option<Key> {
        let invite = self.invite().map(|invite| invite.key);
        let known = self.known();
        known.phones.iter().map(|phone| &phone.key).chain(&invite).find(|key| key.name() == *name).cloned()
    }

    fn attend(self: &Arc<Self>, call: TcpStream) -> io::Result<()> {
        let (mut channel, key) = Channel::answer(call, |name| self.key_of(name))?;
        let mut steps = Steps::new();
        loop {
            let heard = channel.hear()?;
            let asked: Value = serde_json::from_slice(&heard)?;
            if !self.is_seen(&key) {
                // The code of the screen only serves to get a key, and only once.
                return channel.say(self.connect(&key, &asked)?.to_string().as_bytes());
            }
            let mut answer = self.told(&asked, &mut steps);
            let seen = print_of(&answer);
            if asked["seen"] == seen.as_str() {
                answer = json!({"same": true});
            } else {
                answer["seen"] = seen.into();
            }
            channel.say(answer.to_string().as_bytes())?;
        }
    }

    /// Whether the key is of a phone, which has just called.
    fn is_seen(&self, key: &Key) -> bool {
        let mut known = self.known();
        let Some(phone) = known.phones.iter_mut().find(|phone| phone.key == *key) else { return false };
        let now = crate::clock::now();
        let is_new = now - std::mem::replace(&mut phone.last, now) > 600.0;
        if is_new {
            let _ = write(&self.far.home.join(FILE), &known); // it only tells when it was here
        }
        true
    }

    /// Give a phone its own key.
    fn connect(&self, code: &Key, asked: &Value) -> io::Result<Value> {
        let gone = || io::Error::from(io::ErrorKind::PermissionDenied);
        let own = Key::new()?;
        let mut known = self.known();
        let invite = known.invite.take_if(|invite| invite.key == *code).filter(|invite| !invite.left().is_zero());
        if invite.is_none() || asked["do"] != "connect" || known.phones.len() >= PHONES_MAX {
            return Err(gone());
        }
        let name = line(&asked["name"]);
        let name = if name.is_empty() { self.texts().get("phone_unnamed") } else { first(&name, 40) }.to_owned();
        let now = crate::clock::now();
        known.phones.push(Phone { key: own.clone(), name, since: now, last: now });
        if let Err(error) = write(&self.far.home.join(FILE), &known) {
            known.phones.pop();
            known.trouble = Some(error.to_string());
            return Err(error);
        }
        drop(known);
        (self.wake)();
        Ok(json!({"key": hex(own.bytes()), "computer": computer()}))
    }

    /// What a phone gets for each thing that it can ask.
    fn told(&self, asked: &Value, steps: &mut Steps) -> Value {
        let word = |name: &str| asked[name].as_str().unwrap_or_default();
        let answer = match word("do") {
            "here" => Ok(json!({"here": true})),
            "today" => Ok(self.today()),
            "chat" => self.chat(word("project"), word("session"), steps),
            "ask" => self.once(asked),
            "stop" => self.stop(word("project"), word("session"), word("turn")),
            _ => Err(self.texts().get("phone_unknown").to_owned()),
        };
        answer.unwrap_or_else(|why| json!({"error": why}))
    }

    fn today(&self) -> Value {
        let shown = self.far.shown();
        // So that a phone finds it when it changes of network.
        let places: Vec<String> = addresses().iter().map(Ipv4Addr::to_string).collect();
        let chats = shown.chats.iter().take(200).map(|chat| {
            let is_busy = shown.today.working.iter().any(|one| one.place.0 == chat.project && one.place.1 == chat.session);
            json!({"project": chat.project, "session": chat.session, "title": chat.title, "last": chat.last, "pinned": chat.pinned, "busy": is_busy})
        });
        let waiting = shown.today.waiting.iter().map(|one| json!({"project": one.place.0, "session": one.place.1, "text": one.text}));
        let working =
            shown.today.working.iter().map(|one| json!({"project": one.place.0, "session": one.place.1, "text": one.text, "who": one.who}));
        let voices = shown.voices.iter().map(|voice| {
            json!({
                "name": voice.name, "shown": name_of(&voice.name), "left": voice.known_left().map(f64::round),
                "renews": voice.renews, "can": voice.trouble.is_none(),
            })
        });
        json!({
            "computer": computer(), "addresses": places, "ready": shown.is_read, "chats": chats.collect::<Vec<_>>(), "waiting": waiting.collect::<Vec<_>>(),
            "working": working.collect::<Vec<_>>(), "voices": voices.collect::<Vec<_>>(),
        })
    }

    fn chat(&self, project: &str, session: &str, steps: &mut Steps) -> Result<Value, String> {
        self.far.shown(); // so that the window knows that somebody looks
        let turns = self.far.turns(project, session, steps)?;
        let before = turns.len().saturating_sub(TURNS);
        let told: Vec<Value> = turns[before..].iter().map(|turn| told_turn(self.texts(), turn)).collect();
        Ok(json!({"before": before, "turns": told}))
    }

    /// A question that arrives twice has the same number, and is asked once.
    fn once(&self, asked: &Value) -> Result<Value, String> {
        let number = format!("{} {}", first(&line(&asked["number"]), 64), asked["confirmed"] == true);
        let mut known = self.known();
        if let Some((_, answer)) = known.asked.iter().find(|(one, _)| *one == number) {
            return Ok(answer.clone());
        }
        let old = known.asked.len().saturating_sub(REMEMBERED - 1);
        known.asked.drain(..old);
        known.asked.push((number.clone(), json!({"error": self.texts().get("phone_on_its_way")})));
        drop(known);
        let answer = self.ask(asked);
        let mut known = self.known();
        match (&answer, known.asked.iter().position(|(one, _)| *one == number)) {
            (Ok(answer), Some(at)) => known.asked[at].1 = answer.clone(),
            (Err(_), Some(at)) => drop(known.asked.remove(at)), // nothing went out
            _ => {}
        }
        answer
    }

    fn ask(&self, asked: &Value) -> Result<Value, String> {
        let (texts, shown) = (self.texts(), self.far.shown());
        let word = |name: &str| asked[name].as_str().unwrap_or_default().trim().to_owned();
        let (text, project) = (word("text"), word("project"));
        if text.is_empty() || text.chars().count() > ASKED_MAX {
            return Err(texts.with("phone_too_long", &[("most", &ASKED_MAX.to_string())]));
        }
        let asked_in = word("session");
        if !can_ask(&shown.chats, &project, &asked_in) {
            return Err(texts.get("phone_no_chat").to_owned());
        }
        let session = if asked_in.is_empty() { crate::window::new_chat(&project, &shown) } else { asked_in };
        let to: Vec<String> = asked["to"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        if to.len() > 3 || !to.iter().all(|name| shown.voices.iter().any(|voice| voice.name == *name)) {
            return Err(texts.get("phone_unknown").to_owned());
        }
        let question = Question { project, session: session.clone(), text, to, ..Question::default() };
        let reply = acts::send(&self.far.home, &question, asked["confirmed"] == true)?;
        self.far.tell();
        Ok(match reply {
            Reply::Confirm { title, preview, .. } => json!({"confirm": {"title": title, "preview": preview}}),
            _ => json!({"session": session}),
        })
    }

    /// Only what is working in that chat, so a phone cannot name anything else.
    fn stop(&self, project: &str, session: &str, turn: &str) -> Result<Value, String> {
        let turns = self.far.turns(project, session, &mut Steps::new())?;
        let working: Vec<String> = turns.iter().filter(|one| one.id == turn && one.is_working()).map(|one| one.id.clone()).collect();
        acts::stop(&self.far.home, &working)?;
        self.far.tell();
        Ok(json!({"stopped": working.len()}))
    }
}

/// A phone writes where there is already something, or starts a chat of no project. New projects, with their rules, are made at the
/// computer.
fn can_ask(chats: &[Chat], project: &str, session: &str) -> bool {
    let is_there = |chat: &Chat| chat.project == project && (session.is_empty() || chat.session == session);
    project == "general" && session.is_empty() || chats.iter().any(is_there)
}

fn told_turn(texts: &Texts, turn: &Turn) -> Value {
    let answers = turn.answers.iter().map(|answer| {
        let state = match answer.state {
            State::Working => "working",
            State::Done => "done",
            State::Failed => "failed",
        };
        // What the program says of an answer that the user stopped is of no use to them.
        let said = match answer.help {
            _ if answer.ending == "stopped" && state == "failed" => "",
            Some(help) => texts.get(help),
            None => first(&answer.said, SAID_MAX),
        };
        json!({
            "who": name_of(&answer.provider), "provider": answer.provider, "model": answer.model, "state": state,
            "ending": texts.get(answer.ending), "said": said, "seconds": answer.seconds,
        })
    });
    json!({"id": turn.id, "at": turn.at, "asked": first(&turn.asked, SAID_MAX), "agent": turn.is_agent, "answers": answers.collect::<Vec<_>>()})
}

/// A text in one line, without anything that is not seen.
fn line(value: &Value) -> String {
    value.as_str().unwrap_or_default().chars().filter(|letter| !letter.is_control()).collect::<String>().trim().to_owned()
}

fn print_of(answer: &Value) -> String {
    let mut print = DefaultHasher::new();
    answer.to_string().hash(&mut print);
    format!("{:016x}", print.finish())
}

fn computer() -> String {
    let name = ["COMPUTERNAME", "HOSTNAME"].into_iter().find_map(|name| std::env::var(name).ok());
    name.unwrap_or_else(|| "Chorastra".to_owned())
}

fn link(addresses: &[Ipv4Addr], port: u16, secret: &[u8]) -> String {
    let addresses: Vec<String> = addresses.iter().map(Ipv4Addr::to_string).collect();
    format!("chorastra://{}/{port}/{}", addresses.join("-"), hex(secret))
}

/// Networks where only the user's own devices are, among them the ones of Tailscale. Never the internet.
fn is_own_network(from: IpAddr) -> bool {
    let IpAddr::V4(from) = from else { return false };
    let [a, b, ..] = from.octets();
    from.is_private() || from.is_loopback() || from.is_link_local() || (a == 100 && (64..128).contains(&b))
}

/// Where a phone can find this computer. It asks the system by which way it would go, and nothing goes out.
fn addresses() -> Vec<Ipv4Addr> {
    let way = |to: [u8; 4]| {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect((Ipv4Addr::from(to), 9)).ok()?;
        match socket.local_addr().ok()?.ip() {
            IpAddr::V4(own) if is_own_network(own.into()) && !own.is_loopback() => Some(own),
            _ => None,
        }
    };
    // A public address, one of a network at home and the one that Tailscale answers at.
    let mut found: Vec<Ipv4Addr> = [[192, 0, 2, 1], [192, 168, 1, 1], [100, 100, 100, 100]].into_iter().filter_map(way).collect();
    let mut seen = Vec::new();
    found.retain(|one| {
        !seen.contains(one) && {
            seen.push(*one);
            true
        }
    });
    found
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let pair = |two: &[u8]| Some((digit(two[0])? << 4 | digit(*two.get(1)?)?) as u8);
    bytes.chunks(2).map(pair).collect()
}

/// The phones and the port. A key that this user of the computer cannot open is a phone that is not there.
fn read(path: &Path) -> (Vec<Phone>, u16) {
    let kept: Value = std::fs::read(path).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
    let phone = |one: &Value| {
        let key = Key::from(&guard::open(&from_hex(one["key"].as_str()?)?)?)?;
        let time = |name: &str| one[name].as_f64().unwrap_or_default();
        Some(Phone { key, name: line(&one["name"]), since: time("since"), last: time("last") })
    };
    let phones = kept["phones"].as_array().into_iter().flatten().filter_map(phone).take(PHONES_MAX).collect();
    (phones, kept["port"].as_u64().and_then(|port| u16::try_from(port).ok()).unwrap_or_default())
}

fn write(path: &Path, known: &Known) -> io::Result<()> {
    let phone = |one: &Phone| -> io::Result<Value> {
        Ok(json!({"name": one.name, "key": hex(&guard::close(one.key.bytes())?), "since": one.since, "last": one.last}))
    };
    let phones = known.phones.iter().map(phone).collect::<io::Result<Vec<_>>>()?;
    crate::disk::replace(path, json!({"port": known.port, "phones": phones}).to_string().as_bytes())
}

/// Windows keeps the keys so that only this user can open them. Elsewhere the file belongs to its user alone.
#[cfg(windows)]
mod guard {
    use std::io;

    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

    fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() }
    }

    /// Copy what Windows gave and give it back.
    fn taken(out: &CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: Windows filled the pointer and the size, and nobody else uses that memory.
        unsafe {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(Some(HLOCAL(out.pbData.cast())));
            bytes
        }
    }

    pub fn close(bytes: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: both blobs live until it returns, and it only reads the first.
        unsafe { CryptProtectData(&blob(bytes), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }?;
        Ok(taken(&out))
    }

    pub fn open(bytes: &[u8]) -> Option<Vec<u8>> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: as before.
        unsafe { CryptUnprotectData(&blob(bytes), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.ok()?;
        Some(taken(&out))
    }
}

#[cfg(not(windows))]
mod guard {
    pub fn close(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
        Ok(bytes.to_vec())
    }

    pub fn open(bytes: &[u8]) -> Option<Vec<u8>> {
        Some(bytes.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Reader;

    struct Place {
        home: std::path::PathBuf,
        _reader: Reader,
        phones: Arc<Phones>,
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let ids: Vec<Name> = self.phones.list().iter().map(Phone::id).collect();
            self.phones.close();
            ids.iter().for_each(|id| self.phones.forget(id));
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    fn place(name: &str) -> Place {
        let home = std::env::temp_dir().join(format!("chorastra-phone-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let reader = Reader::start(home.clone(), || {});
        let phones = Phones::start(reader.far(), || {});
        Place { home, _reader: reader, phones }
    }

    fn call(phones: &Phones, key: &Key) -> io::Result<Channel> {
        let port = phones.known().port; // who answers needs what they are asked for here
        Channel::call(TcpStream::connect((Ipv4Addr::LOCALHOST, port))?, key)
    }

    fn ask(channel: &mut Channel, asked: &Value) -> io::Result<Value> {
        channel.say(asked.to_string().as_bytes())?;
        Ok(serde_json::from_slice(&channel.hear()?)?)
    }

    /// Put a code on the screen as if there was a network, and connect a phone with it.
    fn connect(phones: &Arc<Phones>, name: &str) -> Key {
        let code = invite(phones);
        let told = ask(&mut call(phones, &code).unwrap(), &json!({"do": "connect", "name": name})).unwrap();
        Key::from(&from_hex(told["key"].as_str().unwrap()).unwrap()).unwrap()
    }

    fn invite(phones: &Arc<Phones>) -> Key {
        phones.listen();
        let secret = [7; 16];
        phones.known().invite = Some(Invite { link: String::new(), key: Key::of(&secret), until: Instant::now() + OPEN });
        Key::of(&secret)
    }

    #[test]
    fn a_phone_writes_only_where_there_is_something() {
        let chats = [Chat { project: "Garden".into(), session: "one".into(), ..Chat::default() }];
        let asked = [("general", ""), ("Garden", ""), ("Garden", "one"), ("Garden", "two"), ("general", "one"), ("Kitchen", "")];
        assert_eq!(asked.map(|(project, session)| can_ask(&chats, project, session)), [true, true, true, false, false, false]);
        assert!(can_ask(&[], "general", ""), "the first question of a new computer");
    }

    #[test]
    fn a_phone_gets_its_own_key_and_the_code_serves_once() {
        let place = place("once");
        assert!(!place.phones.known().is_listening); // nobody can call before the user wants it
        let key = connect(&place.phones, " My\nphone ");
        assert_eq!(place.phones.list()[0].name, "Myphone");
        assert!(call(&place.phones, &Key::of(&[7; 16])).is_err());
        let today = ask(&mut call(&place.phones, &key).unwrap(), &json!({"do": "today"})).unwrap();
        assert!(today["chats"].is_array() && today["voices"].is_array());
        // Another time, the phones and the port are the same, and the file does not have the key as it is.
        let (phones, port) = read(&place.home.join(FILE));
        assert!(phones.len() == 1 && phones[0].key == key && port == place.phones.known().port);
        let kept = std::fs::read_to_string(place.home.join(FILE)).unwrap();
        assert_eq!(kept.contains(&hex(key.bytes())), !cfg!(windows));
    }

    #[test]
    fn a_code_that_is_late_connects_nobody() {
        let place = place("late");
        let code = invite(&place.phones);
        let mut early = call(&place.phones, &code).unwrap();
        place.phones.known().invite.as_mut().unwrap().until = Instant::now();
        assert!(ask(&mut early, &json!({"do": "connect"})).is_err());
        assert!(place.phones.list().is_empty());
        assert!(place.phones.invite().is_none());
    }

    #[test]
    fn a_phone_that_is_taken_away_ends_at_its_next_word() {
        let place = place("away");
        let key = connect(&place.phones, "One");
        let mut open = call(&place.phones, &key).unwrap();
        ask(&mut open, &json!({"do": "today"})).unwrap();
        place.phones.forget(&key.name());
        assert!(ask(&mut open, &json!({"do": "today"})).is_err());
        assert!(call(&place.phones, &key).is_err());
        assert!(read(&place.home.join(FILE)).0.is_empty());
        for _ in 0..100 {
            if !place.phones.known().is_listening {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("it still listens, and nobody can call");
    }

    #[test]
    fn a_phone_can_do_nothing_else() {
        let place = place("else");
        let key = connect(&place.phones, "One");
        let mut open = call(&place.phones, &key).unwrap();
        for asked in [
            json!({"do": "run", "command": "calc"}),
            json!({"do": "ask", "project": "none", "session": "", "text": "hi", "number": "1"}),
            json!({"do": "ask", "project": "none", "text": "", "number": "2"}),
            json!({"do": 7}),
            json!([]),
        ] {
            let told = ask(&mut open, &asked).unwrap();
            assert!(told["error"].is_string(), "{asked} {told}");
        }
    }

    #[test]
    fn what_did_not_change_is_not_sent_again() {
        let place = place("same");
        let key = connect(&place.phones, "One");
        let mut open = call(&place.phones, &key).unwrap();
        let chat = json!({"do": "chat", "project": "a", "session": "b"});
        let first = ask(&mut open, &chat).unwrap();
        let again = ask(&mut open, &json!({"do": "chat", "project": "a", "session": "b", "seen": first["seen"]})).unwrap();
        assert_eq!(again, json!({"same": true}));
    }

    #[test]
    fn only_devices_of_the_user_are_heard() {
        for (from, is_own) in [
            ("192.168.1.9", true),
            ("10.0.0.2", true),
            ("172.16.4.4", true),
            ("127.0.0.1", true),
            ("169.254.1.1", true),
            ("100.101.2.3", true),
            ("100.63.0.1", false),
            ("100.128.0.1", false),
            ("8.8.8.8", false),
            ("172.32.0.1", false),
            ("::1", false),
        ] {
            assert_eq!(is_own_network(from.parse().unwrap()), is_own, "{from}");
        }
    }

    #[test]
    fn the_code_says_where_to_call() {
        let link = link(&[Ipv4Addr::new(192, 168, 1, 20), Ipv4Addr::new(100, 64, 0, 3)], 47811, &[0xab; 16]);
        assert_eq!(link, format!("chorastra://192.168.1.20-100.64.0.3/47811/{}", "ab".repeat(16)));
        assert_eq!(from_hex("00ff7"), None);
        assert_eq!(from_hex("00ff"), Some(vec![0, 255]));
    }

    fn dots(link: &str) -> String {
        let code = qrcode::QrCode::with_error_correction_level(link, qrcode::EcLevel::M).unwrap();
        let dots: String = code.to_colors().iter().map(|one| if *one == qrcode::Color::Dark { '#' } else { '.' }).collect();
        let lines: Vec<&str> = (0..code.width()).map(|row| &dots[row * code.width()..(row + 1) * code.width()]).collect();
        lines.join("\n")
    }

    /// The app of the phone reads these with its own reader. `CHORASTRA_EXPECTED=record` draws them again.
    #[test]
    fn the_app_is_tested_with_the_codes_that_are_drawn() {
        let mut drawn = String::new();
        for count in 1..=4 {
            let addresses: Vec<Ipv4Addr> = (0..count).map(|at| Ipv4Addr::new(192, 168, 100 + at, 200)).collect();
            let link = link(&addresses, 47811, &[0x1d * count; 16]);
            drawn += &format!("{link}\n{}\n", dots(&link));
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../mobile/android/test/codes.txt");
        if std::env::var("CHORASTRA_EXPECTED").is_ok_and(|asked| asked == "record") {
            std::fs::write(&path, &drawn).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap().replace('\r', ""), drawn);
    }

    /// Only for this computer, to use the app in an emulator. `CHORASTRA_PHONE` is the file where the code goes, as a link and as it
    /// is drawn, again each time that one was used. It ends when the file is taken away.
    #[test]
    #[ignore = "CHORASTRA_PHONE has to say where to write the code"]
    fn serve() {
        let Some(file) = std::env::var_os("CHORASTRA_PHONE") else { return };
        let reader = Reader::start(config::home(), || {});
        let phones = Phones::start(reader.far(), || {});
        loop {
            if phones.invite().is_none() {
                phones.open();
                let invite = phones.invite().expect("a network");
                let (_, rest) = invite.link.trim_start_matches("chorastra://").split_once('/').unwrap();
                let link = format!("chorastra://10.0.2.2/{rest}"); // this computer, seen from an emulator
                std::fs::write(Path::new(&file).with_extension("dots"), dots(&link)).unwrap();
                std::fs::write(&file, link).unwrap();
            }
            std::thread::sleep(Duration::from_millis(500));
            if !Path::new(&file).exists() {
                return;
            }
        }
    }
}
