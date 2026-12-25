//! ZIP files: the copies of the data and the bundles of a project.

use std::io::{self, Read, Seek, SeekFrom, Write};

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;

use crate::clock::{date, now, on_calendar};

const LEVEL: u8 = 6;
const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const END_SIZE: usize = 22;
const DEFLATED: u16 = 8;
/// Names are in UTF-8.
const UTF8: u16 = 0x800;
/// Contents are behind a password.
const ENCRYPTED: u16 = 1;

fn crc(content: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut n = 0;
        while n < 256 {
            let mut value = n as u32;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 1 == 1 { 0xedb8_8320 ^ (value >> 1) } else { value >> 1 };
                bit += 1;
            }
            table[n] = value;
            n += 1;
        }
        table
    };
    !content.iter().fold(!0, |crc, byte| TABLE[(crc as u8 ^ byte) as usize] ^ (crc >> 8))
}

fn damaged() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// A file that is being written, one entry at a time.
pub struct Writer<W: Write> {
    out: W,
    written: usize,
    entries: u16,
    central: Vec<u8>,
    /// The time and the day, the way the format keeps them.
    at: [u16; 2],
}

impl<W: Write> Writer<W> {
    pub fn new(out: W) -> Self {
        let at = on_calendar(now()).map_or([0, 0x21], |at| {
            let year = (date(at.count).0 - 1980).clamp(0, 127);
            [(at.hour << 11) | (at.minute << 5) | (at.second / 2), (year << 9) | (at.month << 5) | at.day].map(|part| part as u16)
        });
        Writer { out, written: 0, entries: 0, central: Vec::new(), at }
    }

    pub fn add(&mut self, name: &str, content: &[u8]) -> io::Result<()> {
        let packed = compress_to_vec(content, LEVEL);
        let too_big = |_| io::Error::from(io::ErrorKind::FileTooLarge);
        let mut about = Vec::new();
        for part in [20, UTF8, DEFLATED, self.at[0], self.at[1]] {
            about.extend(part.to_le_bytes());
        }
        for part in [Ok(crc(content)), packed.len().try_into(), content.len().try_into()] {
            about.extend(part.map_err(too_big)?.to_le_bytes());
        }
        about.extend(u16::try_from(name.len()).map_err(too_big)?.to_le_bytes());
        about.extend([0; 2]);

        let offset = u32::try_from(self.written).map_err(too_big)?;
        self.central.extend(CENTRAL.to_le_bytes());
        self.central.extend(20u16.to_le_bytes());
        self.central.extend(&about);
        self.central.extend([0; 6]);
        self.central.extend((0o600u32 << 16).to_le_bytes());
        self.central.extend(offset.to_le_bytes());
        self.central.extend(name.as_bytes());
        self.entries = self.entries.checked_add(1).ok_or(io::ErrorKind::FileTooLarge)?;

        for part in [&LOCAL.to_le_bytes(), about.as_slice(), name.as_bytes(), &packed] {
            self.out.write_all(part)?;
            self.written += part.len();
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        let sizes = [self.central.len(), self.written].map(u32::try_from);
        self.out.write_all(&self.central)?;
        self.out.write_all(&END.to_le_bytes())?;
        self.out.write_all(&[0; 4])?;
        for _ in 0..2 {
            self.out.write_all(&self.entries.to_le_bytes())?;
        }
        for size in sizes {
            self.out.write_all(&size.map_err(|_| io::ErrorKind::FileTooLarge)?.to_le_bytes())?;
        }
        self.out.write_all(&[0; 2])?;
        Ok(self.out)
    }
}

pub struct Entry {
    pub name: String,
    pub size: usize,
    pub is_link: bool,
    method: u16,
    crc: u32,
    packed: usize,
    offset: u64,
}

/// A file that is read. One with anything unusual, such as a password, counts as damaged.
pub struct Reader<R> {
    from: R,
    pub entries: Vec<Entry>,
}

impl<R: Read + Seek> Reader<R> {
    pub fn new(mut from: R) -> io::Result<Self> {
        let whole = from.seek(SeekFrom::End(0))?;
        // The end may have a note after it, which nobody writes here.
        let end = part(&mut from, whole.checked_sub(END_SIZE as u64).ok_or_else(damaged)?, END_SIZE)?;
        let (size, start) = (long(&end, 12), long(&end, 16));
        if long(&end, 0) != END || u64::from(start) + u64::from(size) != whole - END_SIZE as u64 {
            return Err(damaged());
        }
        let all = part(&mut from, start.into(), size as usize)?;
        let (mut rest, mut entries) = (all.as_slice(), Vec::new());
        while !rest.is_empty() {
            if rest.len() < 46 || long(rest, 0) != CENTRAL {
                return Err(damaged());
            }
            let (flags, name_end) = (short(rest, 8), 46 + usize::from(short(rest, 28)));
            let name = rest.get(46..name_end).and_then(|name| std::str::from_utf8(name).ok()).ok_or_else(damaged)?;
            if flags & ENCRYPTED != 0 || flags & UTF8 == 0 && !name.is_ascii() || name.contains('\0') {
                return Err(damaged());
            }
            entries.push(Entry {
                name: name.to_owned(),
                size: long(rest, 24) as usize,
                is_link: (long(rest, 38) >> 16) & 0o170_000 == 0o120_000,
                method: short(rest, 10),
                crc: long(rest, 16),
                packed: long(rest, 20) as usize,
                offset: long(rest, 42).into(),
            });
            let next = name_end + usize::from(short(rest, 30)) + usize::from(short(rest, 32));
            rest = rest.get(next..).ok_or_else(damaged)?;
        }
        if entries.len() != usize::from(short(&end, 10)) {
            return Err(damaged());
        }
        Ok(Reader { from, entries })
    }

    /// The content of an entry, by its place in the list.
    pub fn read(&mut self, at: usize) -> io::Result<Vec<u8>> {
        let entry = &self.entries[at];
        let head = part(&mut self.from, entry.offset, 30)?;
        if long(&head, 0) != LOCAL {
            return Err(damaged());
        }
        let start = entry.offset + 30 + u64::from(short(&head, 26)) + u64::from(short(&head, 28));
        let packed = part(&mut self.from, start, entry.packed)?;
        let content = match entry.method {
            0 => packed,
            DEFLATED => decompress_to_vec_with_limit(&packed, entry.size).map_err(|_| damaged())?,
            _ => return Err(damaged()),
        };
        if content.len() == entry.size && crc(&content) == entry.crc { Ok(content) } else { Err(damaged()) }
    }

    /// The content with that name. Inside, nothing when there is none.
    pub fn named(&mut self, name: &str) -> io::Result<Option<Vec<u8>>> {
        self.entries.iter().rposition(|entry| entry.name == name).map(|at| self.read(at)).transpose()
    }
}

/// Some bytes of a file. The size is what the file says, so nothing is kept for it before it is read.
fn part(from: &mut (impl Read + Seek), start: u64, size: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    from.seek(SeekFrom::Start(start))?;
    from.take(size as u64).read_to_end(&mut out)?;
    if out.len() == size { Ok(out) } else { Err(damaged()) }
}

fn short(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn long(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn packed() -> Vec<u8> {
        let mut zip = Writer::new(Vec::new());
        for (name, content) in [("a/ñ.md", "star ".repeat(500)), ("empty", String::new())] {
            zip.add(name, content.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn what_goes_in_comes_out() {
        assert_eq!(crc(b"123456789"), 0xcbf4_3926);
        let raw = packed();
        assert!(raw.len() < 400, "{}", raw.len());
        let mut zip = Reader::new(Cursor::new(raw)).unwrap();
        assert_eq!(zip.entries.iter().map(|entry| (entry.name.as_str(), entry.size)).collect::<Vec<_>>(), [("a/ñ.md", 2500), ("empty", 0)]);
        assert_eq!(zip.named("a/ñ.md").unwrap().unwrap(), "star ".repeat(500).into_bytes());
        assert_eq!((zip.named("empty").unwrap(), zip.named("other").unwrap()), (Some(Vec::new()), None));
    }

    #[test]
    fn a_damaged_file_is_never_read_as_a_sound_one() {
        let raw = packed();
        let read = |raw: Vec<u8>| {
            let mut zip = Reader::new(Cursor::new(raw))?;
            (0..zip.entries.len()).map(|at| Ok((zip.entries[at].name.clone(), zip.read(at)?))).collect::<io::Result<Vec<_>>>()
        };
        let sound = read(raw.clone()).unwrap();
        for at in 0..raw.len() {
            assert!(read(raw[..at].to_vec()).is_err(), "cut at {at}");
            let mut changed = raw.clone();
            changed[at] ^= 0x55;
            // A changed name or date is still a sound file, but the contents must be the ones that went in.
            if let Ok(found) = read(changed) {
                assert!(found.iter().map(|(_, content)| content).eq(sound.iter().map(|(_, content)| content)), "changed at {at}");
            }
        }
    }
}
