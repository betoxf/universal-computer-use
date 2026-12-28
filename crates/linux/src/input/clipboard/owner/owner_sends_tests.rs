use std::io::{PipeReader, Read};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::thread;

use super::*;

const PAYLOAD_BYTES: usize = 4 << 20;

fn pipe() -> (PipeReader, OwnedFd) {
    let (reader, writer) = std::io::pipe().expect("a pipe");
    (reader, OwnedFd::from(writer))
}

fn payload() -> Arc<[u8]> {
    vec![7_u8; PAYLOAD_BYTES].into()
}

fn drive_to_completion(sends: &mut Sends, bytes: &Arc<[u8]>) {
    let stop = Instant::now() + Duration::from_secs(10);
    while Arc::strong_count(bytes) > 1 {
        assert!(Instant::now() < stop, "the transfers did not finish");
        sends.advance(Instant::now());
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_saturated_owner_closes_the_extra_descriptor_and_reuses_a_freed_slot() {
    let bytes = payload();
    let now = Instant::now();
    let mut sends = Sends::default();
    let mut readers = Vec::new();
    for _ in 0..MAX_TRANSFERS {
        let (reader, writer) = pipe();
        assert!(sends.admit(writer, Arc::clone(&bytes), now));
        readers.push(reader);
    }
    sends.advance(now);
    let (mut refused, writer) = pipe();
    assert!(!sends.admit(writer, Arc::clone(&bytes), now));
    assert_eq!(Arc::strong_count(&bytes), MAX_TRANSFERS + 1);
    let mut nothing = Vec::new();
    refused
        .read_to_end(&mut nothing)
        .expect("the refused reader sees the end");
    assert!(nothing.is_empty());

    let readers: Vec<_> = readers
        .into_iter()
        .map(|mut reader| {
            thread::spawn(move || {
                let mut got = Vec::new();
                reader.read_to_end(&mut got).map(|_| got.len())
            })
        })
        .collect();
    drive_to_completion(&mut sends, &bytes);
    for reader in readers {
        let got = reader.join().expect("a reader thread").expect("a read");
        assert_eq!(got, PAYLOAD_BYTES);
    }
    let (_late, writer) = pipe();
    assert!(sends.admit(writer, Arc::clone(&bytes), Instant::now()));
}

#[test]
fn a_transfer_shares_the_target_bytes_and_releases_them_when_it_finishes() {
    let bytes = payload();
    let mut sends = Sends::default();
    let (mut reader, writer) = pipe();
    let reading = thread::spawn(move || {
        let mut got = Vec::new();
        reader.read_to_end(&mut got).map(|_| got)
    });
    assert!(sends.admit(writer, Arc::clone(&bytes), Instant::now()));
    assert_eq!(Arc::strong_count(&bytes), 2);
    drive_to_completion(&mut sends, &bytes);
    let got = reading.join().expect("a reader thread").expect("a read");
    assert!(got == *bytes, "the reader got the target's bytes");
}

#[test]
fn a_connection_that_hangs_up_ends_the_wait_instead_of_spinning() {
    let (connection, peer) = UnixStream::pair().expect("a socket pair");
    drop(peer);
    assert!(Sends::default().wait(connection.as_fd()).is_err());
}

#[test]
fn a_transfer_is_dropped_at_its_deadline_even_when_its_reader_never_reads() {
    let bytes = payload();
    let now = Instant::now();
    let mut sends = Sends::default();
    let (mut reader, writer) = pipe();
    assert!(sends.admit(writer, Arc::clone(&bytes), now));
    sends.advance(now);
    assert_eq!(Arc::strong_count(&bytes), 2);
    sends.advance(now + SEND_BUDGET);
    assert_eq!(Arc::strong_count(&bytes), 1);
    let mut got = Vec::new();
    reader
        .read_to_end(&mut got)
        .expect("the reader sees the end");
    assert!(got.len() < PAYLOAD_BYTES);
}
