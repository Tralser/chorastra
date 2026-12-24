//! The two things the standard library does not offer: a port nobody else can share, and random secrets.

use std::io;
use std::net::TcpListener;

/// Listen on this computer only. On Windows another program could otherwise take the same port and steal requests.
#[cfg(windows)]
pub fn listen(port: u16) -> io::Result<TcpListener> {
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawSocket, FromRawSocket};

    #[repr(C)]
    struct Address {
        family: u16,
        port: [u8; 2],
        host: [u8; 4],
        zero: [u8; 8],
    }
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSASocketW(family: i32, kind: i32, protocol: i32, info: *const c_void, group: u32, flags: u32) -> usize;
        fn setsockopt(socket: usize, level: i32, option: i32, value: *const c_void, length: i32) -> i32;
        fn bind(socket: usize, address: *const Address, length: i32) -> i32;
        fn listen(socket: usize, backlog: i32) -> i32;
    }
    const INTERNET: u16 = 2;
    const STREAM: i32 = 1;
    const OVERLAPPED_NOT_INHERITED: u32 = 0x01 | 0x80;
    const SOCKET_LEVEL: i32 = 0xffff;
    const EXCLUSIVE_ADDRESS: i32 = !4;

    std::net::UdpSocket::bind(("127.0.0.1", 0))?; // the library starts the sockets of the system on its first use
    let ok = |code: i32| if code == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    let address = Address { family: INTERNET, port: port.to_be_bytes(), host: [127, 0, 0, 1], zero: [0; 8] };
    let yes = 1i32;
    // SAFETY: the socket is checked and owned by the listener at once, which closes it on any later error. Every
    // pointer is to a local value of the length that goes with it.
    unsafe {
        let raw = WSASocketW(i32::from(INTERNET), STREAM, 0, std::ptr::null(), 0, OVERLAPPED_NOT_INHERITED);
        if raw == usize::MAX {
            return Err(io::Error::last_os_error());
        }
        let listener = TcpListener::from_raw_socket(raw as u64);
        let raw = listener.as_raw_socket() as usize;
        ok(setsockopt(raw, SOCKET_LEVEL, EXCLUSIVE_ADDRESS, (&raw const yes).cast(), 4))?;
        ok(bind(raw, &address, size_of::<Address>() as i32))?;
        ok(listen(raw, 128))?;
        Ok(listener)
    }
}

#[cfg(not(windows))]
pub fn listen(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind(("127.0.0.1", port))
}

/// Fill with random bytes.
#[cfg(windows)]
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    #[link(name = "bcryptprimitives", kind = "raw-dylib")]
    unsafe extern "system" {
        fn ProcessPrng(data: *mut u8, length: usize) -> i32;
    }
    // SAFETY: the pointer and the length describe the same slice.
    if unsafe { ProcessPrng(bytes.as_mut_ptr(), bytes.len()) } == 1 { Ok(()) } else { Err(io::Error::other("no random numbers")) }
}

#[cfg(not(windows))]
pub fn random(bytes: &mut [u8]) -> io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(bytes)
}

/// A new secret of 192 bits, safe in an address.
pub fn secret() -> io::Result<String> {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0u8; 24];
    random(&mut bytes)?;
    let letters = bytes.chunks(3).flat_map(|three| {
        let bits = three.iter().fold(0usize, |bits, &byte| bits << 8 | usize::from(byte));
        [18, 12, 6, 0].map(|shift| char::from(LETTERS[bits >> shift & 63]))
    });
    Ok(letters.collect())
}

/// Compare a secret without revealing, by the time it takes, how much of it was right.
pub fn same(given: &str, secret: &str) -> bool {
    let differences = given.bytes().zip(secret.bytes()).fold(0, |all, (a, b)| all | (a ^ b));
    given.len() == secret.len() && std::hint::black_box(differences) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_in_use_is_refused() {
        let first = listen(0).unwrap();
        let port = first.local_addr().unwrap().port();
        assert!(first.local_addr().unwrap().ip().is_loopback());
        assert!(listen(port).is_err());
        assert!(TcpListener::bind(("127.0.0.1", port)).is_err());
        drop(first);
        assert!(listen(port).is_ok());
    }

    #[test]
    fn secrets_are_long_different_and_compared_whole() {
        let (one, two) = (secret().unwrap(), secret().unwrap());
        assert!(one.len() == 32 && one != two && one.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        assert!(same(&one, &one.clone()) && !same(&one, &two) && !same(&one[..31], &one) && !same("", &one));
    }
}
