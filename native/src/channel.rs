//! A closed channel between this computer and a phone that already has a key of it.
//!
//! The phone says which key it has and both make a pair of keys that only serves for this time (X25519). What they say goes with
//! AES-256-GCM, with a key for each direction that comes from both things. So whoever has listened learns nothing if the key of the
//! phone is lost later, and whoever does not have the key can neither answer nor read.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

use crate::server::socket::random;

const VERSION: u8 = 1;
const NAME: usize = 16;
const TAG: usize = 16;
/// How long the first words may take.
const GREETING: Duration = Duration::from_secs(6);
/// How long a phone may be quiet, and an answer may take to go out.
const QUIET: Duration = Duration::from_secs(75);
/// The most that a phone sends at once is a picture, which it makes smaller first.
const HEARD_MAX: usize = 3 * 1024 * 1024;

/// What a phone and this computer both know, and nobody else.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; 32]);

/// How a phone says which key it has, without saying it.
pub type Name = [u8; NAME];

impl Key {
    pub fn new() -> io::Result<Self> {
        let mut key = [0; 32];
        random(&mut key)?;
        Ok(Self(key))
    }

    /// The one that a short secret gives.
    pub fn of(secret: &[u8]) -> Self {
        Self(sealed(secret, &[b"chorastra 1 secret"]))
    }

    pub fn name(&self) -> Name {
        let mut name = [0; NAME];
        name.copy_from_slice(&sealed(&self.0, &[b"chorastra 1 name"])[..NAME]);
        name
    }

    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn from(bytes: &[u8]) -> Option<Self> {
        Some(Self(bytes.try_into().ok()?))
    }
}

fn sealed(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    // A key of any length serves, so there is always one.
    let Ok(mut seal) = <Hmac<Sha256> as Mac>::new_from_slice(key) else { return [0; 32] };
    parts.iter().for_each(|part| seal.update(part));
    seal.finalize().into_bytes().into()
}

/// One direction. The same number is never used twice with a key, which is what the cipher needs.
struct Way {
    cipher: Aes256Gcm,
    count: u64,
}

impl Way {
    fn new(key: &Key, name: &[u8], both: &[&[u8]; 3]) -> Self {
        let key = sealed(&key.0, &[name, both[0], both[1], both[2]]);
        Self { cipher: Aes256Gcm::new(&key.into()), count: 0 }
    }

    fn next(&mut self) -> [u8; 12] {
        let mut number = [0; 12];
        number[4..].copy_from_slice(&self.count.to_be_bytes());
        self.count += 1;
        number
    }

    fn close(&mut self, said: &[u8]) -> io::Result<Vec<u8>> {
        let number = self.next();
        self.cipher.encrypt(Nonce::from_slice(&number), said).map_err(|_| broken())
    }

    fn open(&mut self, heard: &[u8]) -> io::Result<Vec<u8>> {
        let number = self.next();
        self.cipher.decrypt(Nonce::from_slice(&number), heard).map_err(|_| broken())
    }
}

fn broken() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub struct Channel {
    stream: TcpStream,
    mine: Way,
    theirs: Way,
}

impl Channel {
    /// Answer a phone, if one of the keys is the one that it says. Until the first thing it says is read, nobody knows if it has it.
    pub fn answer(mut stream: TcpStream, find: impl FnOnce(&Name) -> Option<Key>) -> io::Result<(Self, Key)> {
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(GREETING))?;
        stream.set_write_timeout(Some(GREETING))?;
        let mut hello = [0; 1 + NAME + 32];
        stream.read_exact(&mut hello)?;
        let mut name = [0; NAME];
        name.copy_from_slice(&hello[1..=NAME]);
        let key = Some(hello[0]).filter(|version| *version == VERSION).and_then(|_| find(&name)).ok_or_else(broken)?;
        let mut theirs = [0; 32];
        theirs.copy_from_slice(&hello[1 + NAME..]);
        let (own, shared) = agree(theirs)?;
        stream.write_all(&own)?;
        let both: [&[u8]; 3] = [&theirs, &own, &shared];
        let (mine, theirs) = (Way::new(&key, b"chorastra 1 from computer", &both), Way::new(&key, b"chorastra 1 from phone", &both));
        Ok((Self { stream, mine, theirs }, key))
    }

    /// The other side, which is what the phone does.
    #[cfg(test)]
    pub fn call(mut stream: TcpStream, key: &Key) -> io::Result<Self> {
        let secret = StaticSecret::from(Key::new()?.0);
        let own = PublicKey::from(&secret).to_bytes();
        stream.write_all(&[&[VERSION][..], &key.name(), &own].concat())?;
        let mut theirs = [0; 32];
        stream.read_exact(&mut theirs)?;
        let shared = secret.diffie_hellman(&PublicKey::from(theirs)).to_bytes();
        let both: [&[u8]; 3] = [&own, &theirs, &shared];
        let (mine, theirs) = (Way::new(key, b"chorastra 1 from phone", &both), Way::new(key, b"chorastra 1 from computer", &both));
        Ok(Self { stream, mine, theirs })
    }

    pub fn hear(&mut self) -> io::Result<Vec<u8>> {
        let mut size = [0; 4];
        self.stream.read_exact(&mut size)?;
        let size = u32::from_be_bytes(size) as usize;
        if !(TAG..=self.most()).contains(&size) {
            return Err(broken());
        }
        let mut heard = vec![0; size];
        self.stream.read_exact(&mut heard)?;
        let said = self.theirs.open(&heard)?;
        self.stream.set_read_timeout(Some(QUIET))?;
        self.stream.set_write_timeout(Some(QUIET))?;
        Ok(said)
    }

    /// Whoever has not shown yet that they have the key gets no room to fill.
    fn most(&self) -> usize {
        if self.theirs.count == 0 { 4096 } else { HEARD_MAX }
    }

    pub fn say(&mut self, said: &[u8]) -> io::Result<()> {
        let closed = self.mine.close(said)?;
        let size = u32::try_from(closed.len()).map_err(|_| broken())?;
        self.stream.write_all(&[&size.to_be_bytes()[..], &closed].concat())
    }
}

/// A key for this time and what both share with it.
fn agree(theirs: [u8; 32]) -> io::Result<([u8; 32], [u8; 32])> {
    let secret = StaticSecret::from(Key::new()?.0);
    let shared = secret.diffie_hellman(&PublicKey::from(theirs));
    if !shared.was_contributory() {
        return Err(broken());
    }
    Ok((PublicKey::from(&secret).to_bytes(), shared.to_bytes()))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// Both sides of a call. The computer knows one key and the phone uses the other.
    fn pair(known: Key, used: Key) -> (io::Result<(Channel, Key)>, io::Result<Channel>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let phone = std::thread::spawn(move || Channel::call(TcpStream::connect(address).unwrap(), &used));
        let name = known.name();
        let computer = Channel::answer(listener.accept().unwrap().0, |asked| (*asked == name).then_some(known));
        let computer = computer.inspect_err(|_| drop(listener));
        (computer, phone.join().unwrap())
    }

    #[test]
    fn both_hear_what_the_other_says() {
        let key = Key::new().unwrap();
        let (computer, phone) = pair(key.clone(), key);
        let ((mut computer, _), mut phone) = (computer.unwrap(), phone.unwrap());
        for said in ["one", "", "ñandú"] {
            phone.say(said.as_bytes()).unwrap();
            assert_eq!(computer.hear().unwrap(), said.as_bytes());
            computer.say(&[said.as_bytes(), b"!"].concat()).unwrap();
            assert_eq!(phone.hear().unwrap(), [said.as_bytes(), b"!"].concat());
        }
    }

    #[test]
    fn a_phone_with_another_key_gets_nothing() {
        let (computer, phone) = pair(Key::new().unwrap(), Key::new().unwrap());
        assert!(computer.is_err());
        assert!(phone.is_err()); // not even whether it is Chorastra
    }

    #[test]
    fn who_only_knows_the_name_of_a_key_cannot_speak() {
        let key = Key::new().unwrap();
        let (computer, phone) = pair(key.clone(), key);
        let ((mut computer, _), mut phone) = (computer.unwrap(), phone.unwrap());
        phone.mine = Way::new(&Key::new().unwrap(), b"chorastra 1 from phone", &[b"", b"", b""]);
        phone.say(b"{}").unwrap();
        assert!(computer.hear().is_err());
    }

    #[test]
    fn what_was_said_does_not_serve_again() {
        let key = Key::new().unwrap();
        let (computer, phone) = pair(key.clone(), key);
        let ((mut computer, _), mut phone) = (computer.unwrap(), phone.unwrap());
        let closed = phone.mine.close(b"stop").unwrap();
        let sent = [&(closed.len() as u32).to_be_bytes()[..], &closed].concat();
        phone.stream.write_all(&sent).unwrap();
        phone.stream.write_all(&sent).unwrap();
        assert_eq!(computer.hear().unwrap(), b"stop");
        assert!(computer.hear().is_err());
    }

    #[test]
    fn nobody_makes_it_keep_much_room() {
        let key = Key::new().unwrap();
        let (computer, phone) = pair(key.clone(), key);
        let ((mut computer, _), mut phone) = (computer.unwrap(), phone.unwrap());
        phone.stream.write_all(&u32::MAX.to_be_bytes()).unwrap();
        assert!(computer.hear().is_err());
    }

    #[test]
    fn a_key_of_nobody_is_refused() {
        assert!(agree([0; 32]).is_err());
    }

    /// The app of the phone makes the same ones: `mobile/android` has these values in its own check.
    #[test]
    fn a_secret_always_gives_the_same_key() {
        let key = Key::of(&[7; 16]);
        let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        assert_eq!(hex(key.bytes()), "5a3094e63d3a2cb1adeb2aa8c7c7ad82430349736287abb0d4b4d024feda3a57");
        assert_eq!(hex(&key.name()), "ed9e87a0a528776a3761d8b098262f99");
    }
}
