// SPDX-License-Identifier: Apache-2.0

use std::{
    io::{self, Read, Write},
    net::{IpAddr, TcpStream},
    time::{Duration, Instant},
};

use crate::TvError;

const PORT: u16 = 9991;
const SSH_PORT: u16 = 9922;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// The key has less than 2 KB.
const MAX_ANSWER: usize = 16 * 1024;

/// Downloads the private key that the TV offers while "Key Server" is on in its Developer Mode app. It is encrypted with the
/// passphrase that the same app shows.
pub fn fetch_private_key(address: IpAddr) -> Result<String, TvError> {
    match fetch(address, PORT) {
        Ok(Some(key)) => Ok(key),
        Ok(None) => Err(TvError::KeyServerOff),
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Err(TvError::KeyServerOff),
        // The TV may ignore connections to closed ports, then only another port tells whether it is there.
        Err(_) if answers(address, SSH_PORT) => Err(TvError::KeyServerOff),
        Err(_) => Err(TvError::Unreachable),
    }
}

fn answers(address: IpAddr, port: u16) -> bool {
    match TcpStream::connect_timeout(&(address, port).into(), CONNECT_TIMEOUT) {
        Ok(_) => true,
        Err(e) => e.kind() == io::ErrorKind::ConnectionRefused,
    }
}

/// Returns `None` if there is a web server, but it does not have a key.
fn fetch(address: IpAddr, port: u16) -> io::Result<Option<String>> {
    let connect = || TcpStream::connect_timeout(&(address, port).into(), CONNECT_TIMEOUT);
    let mut stream = connect().or_else(|e| match e.kind() {
        io::ErrorKind::ConnectionRefused => Err(e),
        // A TV that wakes up may miss the first attempt.
        _ => connect(),
    })?;
    let deadline = Instant::now() + ANSWER_TIMEOUT;
    stream.set_write_timeout(Some(ANSWER_TIMEOUT))?;
    // Version 1.0, so that the answer simply ends with the connection.
    stream.write_all(b"GET /webos_rsa HTTP/1.0\r\nConnection: close\r\n\r\n")?;

    let mut answer = Vec::new();
    let mut part = [0; 4096];
    while answer.len() < MAX_ANSWER {
        let left = deadline.saturating_duration_since(Instant::now());
        stream.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        match stream.read(&mut part)? {
            0 => break,
            n => answer.extend_from_slice(&part[..n]),
        }
    }
    Ok(parse_answer(&answer))
}

fn parse_answer(answer: &[u8]) -> Option<String> {
    let answer = std::str::from_utf8(answer).ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?;
    let key = body.trim();
    let is_key = key.starts_with("-----BEGIN ") && key.ends_with(" PRIVATE KEY-----");
    (status == "200" && is_key).then(|| format!("{key}\n"))
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, thread};

    use super::*;

    const LOCALHOST: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    fn fetch_from(answer: &'static str) -> io::Result<Option<String>> {
        let listener = TcpListener::bind((LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 100];
            let length = stream.read(&mut request).unwrap();
            assert!(request[..length].starts_with(b"GET /webos_rsa HTTP/1.0\r\n"));
            stream.write_all(answer.as_bytes()).unwrap();
        });
        let result = fetch(LOCALHOST, port);
        server.join().unwrap();
        result
    }

    #[test]
    fn the_key_is_taken_out_of_the_answer() {
        let answer = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n\
                      -----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\n\n";
        let key = fetch_from(answer).unwrap().unwrap();
        assert_eq!(
            key,
            "-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\n"
        );
    }

    #[test]
    fn other_answers_are_not_taken_for_a_key() {
        for answer in [
            "HTTP/1.1 404 Not Found\r\n\r\n-----BEGIN RSA PRIVATE KEY-----\n-----END RSA PRIVATE KEY-----",
            "HTTP/1.1 200 OK\r\n\r\n<html>Hello</html>",
            "HTTP/1.1 200 OK",
            "",
        ] {
            assert!(fetch_from(answer).unwrap().is_none());
        }
    }

    #[test]
    fn a_closed_port_is_an_error() {
        let port = TcpListener::bind((LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(
            fetch(LOCALHOST, port).unwrap_err().kind(),
            io::ErrorKind::ConnectionRefused
        );
    }
}
