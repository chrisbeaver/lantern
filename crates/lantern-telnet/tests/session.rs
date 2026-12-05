//! A simulated telnet client talking to `accept` over an in-memory pipe.

#![allow(clippy::unwrap_used, clippy::expect_used)] // test code may panic

use std::time::Duration;

use lantern_telnet::{accept, opt, DO, IAC, SB, SE, WILL};
use lantern_term::Charset;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn read_some(s: &mut tokio::io::DuplexStream) -> Vec<u8> {
    let mut buf = [0u8; 1024];
    match tokio::time::timeout(Duration::from_millis(500), s.read(&mut buf)).await {
        Ok(Ok(n)) => buf[..n].to_vec(),
        _ => Vec::new(),
    }
}

#[tokio::test]
async fn full_client_negotiates_and_resizes() {
    let (server_end, mut client) = tokio::io::duplex(4096);
    let server = tokio::spawn(accept(server_end, "test"));

    let offer = read_some(&mut client).await;
    assert!(offer.windows(3).any(|w| w == [IAC, DO, opt::NAWS]));
    assert!(offer.windows(3).any(|w| w == [IAC, WILL, opt::ECHO]));

    client
        .write_all(&[
            IAC,
            WILL,
            opt::NAWS,
            IAC,
            SB,
            opt::NAWS,
            0,
            100,
            0,
            30,
            IAC,
            SE,
        ])
        .await
        .unwrap();
    client.write_all(&[IAC, WILL, opt::TTYPE]).await.unwrap();
    let req = read_some(&mut client).await;
    assert_eq!(req, vec![IAC, SB, opt::TTYPE, 1, IAC, SE]);
    let mut ttype = vec![IAC, SB, opt::TTYPE, 0];
    ttype.extend_from_slice(b"SyncTERM");
    ttype.extend_from_slice(&[IAC, SE]);
    client.write_all(&ttype).await.unwrap();

    let mut session = server.await.unwrap().unwrap();
    {
        let info = session.info.borrow();
        assert_eq!((info.width, info.height), (100, 30));
        assert_eq!(info.term_type, "syncterm");
        assert_eq!(info.charset, Charset::Cp437);
    }

    // Data passes through both ways; IAC is escaped on output.
    client.write_all(b"hi\r\0").await.unwrap();
    let mut buf = [0u8; 16];
    let n = session.reader.read(&mut buf).await.unwrap();
    assert_eq!(&buf[..n], b"hi\r");
    session.writer.write_all(&[b'x', 0xff]).await.unwrap();
    assert_eq!(read_some(&mut client).await, vec![b'x', IAC, IAC]);

    // Mid-session resize reaches TermInfo.
    client
        .write_all(&[IAC, SB, opt::NAWS, 0, 80, 0, 25, IAC, SE])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), session.info.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.info.borrow().height, 25);
}

#[tokio::test]
async fn raw_client_gets_defaults_quickly() {
    let (server_end, mut client) = tokio::io::duplex(4096);
    let started = std::time::Instant::now();
    let server = tokio::spawn(accept(server_end, "raw"));
    let _ = read_some(&mut client).await; // our offer, ignored by a raw client
    let session = server.await.unwrap().unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(session.info.borrow().width, 80);
}

#[tokio::test]
async fn client_hangup_closes_session() {
    let (server_end, client) = tokio::io::duplex(4096);
    let server = tokio::spawn(accept(server_end, "x"));
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(client);
    // Either negotiation fails or the session reads EOF.
    if let Ok(Ok(mut s)) = server.await {
        let mut buf = [0u8; 8];
        assert_eq!(s.reader.read(&mut buf).await.unwrap_or(0), 0);
    }
}
