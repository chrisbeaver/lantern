//! PROXY protocol v1, for listeners behind a TCP proxy such as nginx's stream module.
//!
//! The proxy opens each connection with one line naming the real caller:
//! `PROXY TCP4 203.0.113.7 198.51.100.1 50123 23\r\n`. Without it every caller would
//! appear to come from the proxy itself.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};

/// Longest header the v1 specification allows, including the CRLF.
const MAX_HEADER: usize = 107;
/// The proxy sends its header as soon as it connects, so this only catches strays.
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);

fn bad(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// Read the header from a new connection and return the caller's address, or `socket_addr`
/// when the proxy doesn't know it (`PROXY UNKNOWN`). Reads nothing past the header.
pub async fn read_header<S>(stream: &mut S, socket_addr: SocketAddr) -> io::Result<SocketAddr>
where
    S: AsyncRead + Unpin,
{
    let line = tokio::time::timeout(HEADER_TIMEOUT, read_line(stream))
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    Ok(parse(&line)?.unwrap_or(socket_addr))
}

/// Read up to CRLF (not returned). One byte at a time, because whatever follows belongs to
/// the caller's session.
async fn read_line<S>(stream: &mut S) -> io::Result<Vec<u8>>
where
    S: AsyncRead + Unpin,
{
    let mut line = Vec::with_capacity(MAX_HEADER);
    while line.len() < MAX_HEADER {
        line.push(stream.read_u8().await?);
        if line.ends_with(b"\r\n") {
            line.truncate(line.len() - 2);
            return Ok(line);
        }
    }
    Err(bad("PROXY header too long"))
}

/// Parse a header line; `None` means the proxy doesn't know the caller's address.
fn parse(line: &[u8]) -> io::Result<Option<SocketAddr>> {
    let line = std::str::from_utf8(line).map_err(|_| bad("PROXY header isn't text"))?;
    let mut fields = line.split(' ');
    if fields.next() != Some("PROXY") {
        return Err(bad("no PROXY header"));
    }
    let family = fields.next();
    if family == Some("UNKNOWN") {
        return Ok(None);
    }
    let (Some(source), Some(_dest), Some(port), Some(_dest_port), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return Err(bad("malformed PROXY header"));
    };
    let ip = match family {
        Some("TCP4") => source.parse::<Ipv4Addr>().ok().map(IpAddr::V4),
        Some("TCP6") => source.parse::<Ipv6Addr>().ok().map(IpAddr::V6),
        _ => None,
    };
    match (ip, port.parse()) {
        (Some(ip), Ok(port)) => Ok(Some(SocketAddr::new(ip, port))),
        _ => Err(bad("bad address in PROXY header")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fallback() -> SocketAddr {
        "127.0.0.1:9".parse().unwrap()
    }

    async fn read(mut input: &[u8]) -> io::Result<SocketAddr> {
        read_header(&mut input, fallback()).await
    }

    #[tokio::test]
    async fn reads_the_callers_address() {
        let v4 = read(b"PROXY TCP4 203.0.113.7 198.51.100.1 50123 23\r\n").await;
        assert_eq!(v4.unwrap(), "203.0.113.7:50123".parse().unwrap());
        let v6 = read(b"PROXY TCP6 2001:db8::7 2001:db8::1 50123 22\r\n").await;
        assert_eq!(v6.unwrap(), "[2001:db8::7]:50123".parse().unwrap());
    }

    #[tokio::test]
    async fn unknown_keeps_the_socket_address() {
        assert_eq!(read(b"PROXY UNKNOWN\r\n").await.unwrap(), fallback());
    }

    #[tokio::test]
    async fn leaves_what_follows_for_the_session() {
        let mut input: &[u8] = b"PROXY TCP4 203.0.113.7 198.51.100.1 50123 22\r\nSSH-2.0-x\r\n";
        read_header(&mut input, fallback()).await.unwrap();
        assert_eq!(input, b"SSH-2.0-x\r\n");
    }

    #[tokio::test]
    async fn refuses_anything_else() {
        let cases: [&[u8]; 10] = [
            b"",
            b"SSH-2.0-OpenSSH_9.6\r\n",
            b"PROXY\r\n",
            b"PROXY TCP4 203.0.113.7\r\n",
            b"PROXY TCP4 203.0.113.7 198.51.100.1 50123 23 extra\r\n",
            b"PROXY TCP4 2001:db8::7 198.51.100.1 50123 23\r\n",
            b"PROXY TCP6 203.0.113.7 198.51.100.1 50123 23\r\n",
            b"PROXY TCP4 203.0.113.7 198.51.100.1 99999 23\r\n",
            b"\xff\xfe\r\n",
            &[b'P'; 500],
        ];
        for case in cases {
            let shown = String::from_utf8_lossy(case);
            assert!(read(case).await.is_err(), "accepted {shown:?}");
        }
    }

    #[tokio::test]
    async fn gives_up_on_a_silent_connection() {
        let (mut ours, _theirs) = tokio::io::duplex(64);
        let err = read_header(&mut ours, fallback()).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
}
