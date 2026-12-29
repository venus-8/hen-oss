//! Direct dictation into AcuLux Client over its Unix socket (contract v1,
//! issue #28), so no clipboard write and no posted key is needed.

use std::ffi::c_void;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::{OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFData, CFDictionary, CFRetained, CFString, CFType};

pub(crate) const CLIENT_BUNDLE_ID: &str = "dev.acu-lux";

const VERSION: u8 = 1;
const ID_BYTES: usize = 16;
const MAX_TEXT_BYTES: usize = 1_048_575;
const REPLY_BYTES: usize = 19;
const CONNECT_LIMIT: Duration = Duration::from_millis(200);
/// From the start of the connect to the complete reply.
const REPLY_LIMIT: Duration = Duration::from_secs(1);

/// What became of a phrase handed to AcuLux.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    /// AcuLux passed it to the paired Mac: nothing else to do.
    Accepted,
    /// It belongs to a local field of AcuLux: paste it as usual.
    Local,
    /// AcuLux did not and will not send it.
    Rejected(Rejection),
    /// AcuLux never got it: paste it as usual.
    Fallback,
    /// AcuLux may have sent it: pasting or retrying could type it twice.
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Rejection {
    Disabled,
    NoRoute,
    Locked,
    Busy,
    Invalid,
}

/// Hands `text` to the AcuLux Client of this user.
pub(crate) fn send(text: &str) -> Outcome {
    match crate::app_paths::home_dir() {
        Some(home) => send_to(&socket_path(&home), text, is_signed_client),
        None => Outcome::Fallback,
    }
}

fn socket_path(home: &Path) -> PathBuf {
    home.join("Library/Application Support/AcuLux/dictation.sock")
}

/// One request and its reply. `peer_is_client` must approve the other end
/// before a byte is written.
fn send_to(path: &Path, text: &str, peer_is_client: impl FnOnce(&UnixStream) -> bool) -> Outcome {
    let mut id = [0; ID_BYTES];
    if getrandom::fill(&mut id).is_err() {
        return Outcome::Fallback;
    }
    let Some(request) = encode_request(&id, text) else {
        return Outcome::Fallback;
    };
    let deadline = Instant::now() + REPLY_LIMIT;
    let Some(mut stream) = connect(path) else {
        return Outcome::Fallback;
    };
    if !peer_is_client(&stream) {
        tracing::warn!("the AcuLux socket's owner failed the signature check");
        return Outcome::Fallback;
    }
    if !write_by(&mut stream, &request, deadline) {
        return Outcome::Fallback;
    }
    // Read even after a failed write: a client that rejects the peer replies
    // and closes without reading the request.
    read_reply(&mut stream, deadline).map_or(Outcome::Unknown, |reply| decode_reply(&reply, &id))
}

/// `u32` length, then version, id and text. `None` for a text the contract
/// has no room for.
fn encode_request(id: &[u8; ID_BYTES], text: &str) -> Option<Vec<u8>> {
    if !(1..=MAX_TEXT_BYTES).contains(&text.len()) {
        return None;
    }
    let length = 1 + ID_BYTES + text.len();
    let mut request = Vec::with_capacity(4 + length);
    request.extend_from_slice(&u32::try_from(length).ok()?.to_be_bytes());
    request.push(VERSION);
    request.extend_from_slice(id);
    request.extend_from_slice(text.as_bytes());
    Some(request)
}

/// Version, the request's id, status and reason.
fn decode_reply(reply: &[u8; REPLY_BYTES], id: &[u8; ID_BYTES]) -> Outcome {
    let (version, echoed) = (reply[0], &reply[1..1 + ID_BYTES]);
    let (status, reason) = (reply[1 + ID_BYTES], reply[2 + ID_BYTES]);
    // A client rejects the peer before it reads the request, so that reply
    // carries no id of ours.
    let peer_rejected = (status, reason) == (2, 7);
    if version != VERSION || (echoed != id && !peer_rejected) {
        return Outcome::Unknown;
    }
    match (status, reason) {
        (0, 0) => Outcome::Accepted,
        (1, 0) => Outcome::Local,
        (2, 1) => Outcome::Rejected(Rejection::Disabled),
        (2, 2) => Outcome::Rejected(Rejection::NoRoute),
        (2, 3) => Outcome::Rejected(Rejection::Locked),
        (2, 4) => Outcome::Rejected(Rejection::Busy),
        (2, 5) => Outcome::Rejected(Rejection::Invalid),
        // Unknown version, and a Hen whose signature the client refuses.
        (2, 6 | 7) => Outcome::Fallback,
        _ => Outcome::Unknown,
    }
}

/// A non-blocking stream, or `None` without one inside [`CONNECT_LIMIT`].
/// A path too long for a socket address fails here like a missing socket.
fn connect(path: &Path) -> Option<UnixStream> {
    let path = path.to_owned();
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("aculux-connect".into())
        .spawn(move || {
            let _ = sender.send(UnixStream::connect(path));
        })
        .ok()?;
    let stream = receiver.recv_timeout(CONNECT_LIMIT).ok()?.ok()?;
    stream.set_nonblocking(true).ok()?;
    refuse_sigpipe(&stream);
    Some(stream)
}

/// A write to a client that has closed must fail with `EPIPE`, not raise
/// `SIGPIPE`. The result is ignored: macOS refuses options once the peer has
/// closed, and the standard library set this one when it made the socket.
fn refuse_sigpipe(stream: &UnixStream) {
    let on: libc::c_int = 1;
    // SAFETY: an option value of the size given.
    unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            ptr::from_ref(&on).cast(),
            size_of_val(&on) as libc::socklen_t,
        );
    }
}

/// Waits for `events` on `stream` until `deadline`. `poll`, not a socket
/// timeout: macOS refuses to set one once the peer has closed, with its reply
/// still unread.
fn ready(stream: &UnixStream, events: libc::c_short, deadline: Instant) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let mut entry = libc::pollfd {
            fd: stream.as_raw_fd(),
            events,
            revents: 0,
        };
        let millis = left.as_millis().max(1) as libc::c_int;
        // SAFETY: one valid entry for a descriptor `stream` keeps open.
        match unsafe { libc::poll(&mut entry, 1, millis) } {
            1.. => return true,
            0 => return false,
            _ if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted => {}
            _ => return false,
        }
    }
}

/// Writes `bytes` until `deadline` or the first failure. `false` when nothing
/// went and no write failed, so the client can't have answered.
fn write_by(stream: &mut UnixStream, bytes: &[u8], deadline: Instant) -> bool {
    let mut written = 0;
    while written < bytes.len() && ready(stream, libc::POLLOUT, deadline) {
        match stream.write(&bytes[written..]) {
            Ok(0) => return true,
            Ok(count) => written += count,
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(_) => return true,
        }
    }
    written > 0
}

fn read_exact_by(stream: &mut UnixStream, buffer: &mut [u8], deadline: Instant) -> Option<()> {
    let mut read = 0;
    while read < buffer.len() {
        if !ready(stream, libc::POLLIN, deadline) {
            return None;
        }
        match stream.read(&mut buffer[read..]) {
            Ok(0) => return None,
            Ok(count) => read += count,
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(_) => return None,
        }
    }
    Some(())
}

fn read_reply(stream: &mut UnixStream, deadline: Instant) -> Option<[u8; REPLY_BYTES]> {
    let mut length = [0; 4];
    read_exact_by(stream, &mut length, deadline)?;
    if u32::from_be_bytes(length) as usize != REPLY_BYTES {
        return None;
    }
    let mut reply = [0; REPLY_BYTES];
    read_exact_by(stream, &mut reply, deadline)?;
    Some(reply)
}

/// `SecCSFlags`: ask for the certificate and team of a code object.
const SIGNING_INFORMATION: u32 = 1 << 1;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecGuestAttributeAudit: &'static CFString;
    static kSecCodeInfoTeamIdentifier: &'static CFString;
    fn SecCodeCopySelf(flags: u32, code: *mut *const c_void) -> i32;
    fn SecCodeCopyGuestWithAttributes(
        host: *const c_void,
        attributes: *const c_void,
        flags: u32,
        guest: *mut *const c_void,
    ) -> i32;
    fn SecRequirementCreateWithString(
        text: *const c_void,
        flags: u32,
        requirement: *mut *const c_void,
    ) -> i32;
    fn SecCodeCheckValidity(code: *const c_void, flags: u32, requirement: *const c_void) -> i32;
    fn SecCodeCopySigningInformation(
        code: *const c_void,
        flags: u32,
        information: *mut *const c_void,
    ) -> i32;
}

/// Takes over the reference a Security "Copy" or "Create" call returned.
fn owned(status: i32, reference: *const c_void) -> Option<CFRetained<CFType>> {
    let reference = NonNull::new(reference.cast_mut().cast::<CFType>())?;
    // SAFETY: a non-null result of a Create-rule call is one retain of ours.
    let reference = unsafe { CFRetained::from_raw(reference) };
    (status == 0).then_some(reference)
}

fn raw(reference: &CFType) -> *const c_void {
    ptr::from_ref(reference).cast()
}

/// The team that signed this process, or `None` for an ad-hoc signature.
fn own_team() -> Option<&'static str> {
    static TEAM: OnceLock<Option<String>> = OnceLock::new();
    TEAM.get_or_init(read_own_team).as_deref()
}

fn read_own_team() -> Option<String> {
    let mut code = ptr::null();
    // SAFETY: an out pointer for one reference.
    let status = unsafe { SecCodeCopySelf(0, &mut code) };
    let code = owned(status, code)?;
    let mut information = ptr::null();
    // SAFETY: a live code object and an out pointer for one reference.
    let status =
        unsafe { SecCodeCopySigningInformation(raw(&code), SIGNING_INFORMATION, &mut information) };
    let information = owned(status, information)?
        .downcast::<CFDictionary>()
        .ok()?;
    // SAFETY: signing information is keyed by strings and holds CF objects.
    let information = unsafe { information.cast_unchecked::<CFString, CFType>() };
    // SAFETY: a constant of the Security framework.
    let team = information.get(unsafe { kSecCodeInfoTeamIdentifier })?;
    let team = team.downcast::<CFString>().ok()?.to_string();
    // It goes into a requirement string.
    (!team.is_empty() && team.bytes().all(|byte| byte.is_ascii_alphanumeric())).then_some(team)
}

fn requirement(identifier: &str, team: &str) -> String {
    format!(
        "anchor apple generic and identifier \"{identifier}\" \
         and certificate leaf[subject.OU] = \"{team}\""
    )
}

/// The audit token of the process at the other end, which, unlike its pid,
/// can't come to name another process.
fn peer_audit_token(stream: &UnixStream) -> Option<[u8; 32]> {
    let mut token = [0_u8; 32];
    let mut length = token.len() as libc::socklen_t;
    // SAFETY: `token` has `length` bytes of room.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut length,
        )
    };
    (status == 0 && length as usize == token.len()).then_some(token)
}

/// Whether the running code at the other end of `stream` satisfies `text`.
fn peer_satisfies(stream: &UnixStream, text: &str) -> bool {
    let Some(token) = peer_audit_token(stream) else {
        return false;
    };
    let token = CFData::from_bytes(&token);
    // SAFETY: a constant of the Security framework.
    let key = unsafe { kSecGuestAttributeAudit };
    let attributes = CFDictionary::from_slices(&[key], &[&*token]);
    let mut peer = ptr::null();
    // SAFETY: live attributes and an out pointer for one reference.
    let status = unsafe {
        SecCodeCopyGuestWithAttributes(
            ptr::null(),
            ptr::from_ref(&*attributes).cast(),
            0,
            &mut peer,
        )
    };
    let Some(peer) = owned(status, peer) else {
        return false;
    };
    let text = CFString::from_str(text);
    let mut parsed = ptr::null();
    // SAFETY: a live string and an out pointer for one reference.
    let status =
        unsafe { SecRequirementCreateWithString(ptr::from_ref(&*text).cast(), 0, &mut parsed) };
    let Some(parsed) = owned(status, parsed) else {
        return false;
    };
    // SAFETY: a live code object and requirement.
    unsafe { SecCodeCheckValidity(raw(&peer), 0, raw(&parsed)) == 0 }
}

/// AcuLux Client signed by this process's own team.
fn is_signed_client(stream: &UnixStream) -> bool {
    own_team().is_some_and(|team| peer_satisfies(stream, &requirement(CLIENT_BUNDLE_ID, team)))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread::JoinHandle;

    use super::*;

    /// A socket path in its own folder, short enough for a socket address.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "hen-al-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn socket(&self) -> PathBuf {
            self.0.join("d.sock")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A fake client that takes one connection.
    fn listen<T: Send + 'static>(
        folder: &Folder,
        serve: impl FnOnce(UnixStream) -> T + Send + 'static,
    ) -> JoinHandle<T> {
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || serve(listener.accept().unwrap().0))
    }

    /// The request's id and text.
    fn read_request(stream: &mut UnixStream) -> ([u8; ID_BYTES], Vec<u8>) {
        let mut length = [0; 4];
        stream.read_exact(&mut length).unwrap();
        let mut body = vec![0; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut body).unwrap();
        assert_eq!(body[0], VERSION);
        let id = body[1..1 + ID_BYTES].try_into().unwrap();
        (id, body.split_off(1 + ID_BYTES))
    }

    fn reply(version: u8, id: &[u8], status: u8, reason: u8) -> Vec<u8> {
        let mut reply = (REPLY_BYTES as u32).to_be_bytes().to_vec();
        reply.push(version);
        reply.extend_from_slice(id);
        reply.extend_from_slice(&[status, reason]);
        reply
    }

    /// The outcome against a client that answers with `answer(id)` and closes.
    fn outcome_of(answer: impl FnOnce([u8; ID_BYTES]) -> Vec<u8> + Send + 'static) -> Outcome {
        let folder = Folder::new();
        let client = listen(&folder, |mut stream| {
            let (id, _) = read_request(&mut stream);
            stream.write_all(&answer(id)).unwrap();
        });
        let outcome = send_to(&folder.socket(), "phrase", |_| true);
        client.join().unwrap();
        outcome
    }

    #[test]
    fn each_status_and_reason_has_its_outcome() {
        for (status, reason, expected) in [
            (0, 0, Outcome::Accepted),
            (1, 0, Outcome::Local),
            (2, 1, Outcome::Rejected(Rejection::Disabled)),
            (2, 2, Outcome::Rejected(Rejection::NoRoute)),
            (2, 3, Outcome::Rejected(Rejection::Locked)),
            (2, 4, Outcome::Rejected(Rejection::Busy)),
            (2, 5, Outcome::Rejected(Rejection::Invalid)),
            (2, 6, Outcome::Fallback),
            (2, 7, Outcome::Fallback),
            (2, 0, Outcome::Unknown),
            (2, 8, Outcome::Unknown),
            (0, 1, Outcome::Unknown),
            (3, 0, Outcome::Unknown),
        ] {
            assert_eq!(
                outcome_of(move |id| reply(VERSION, &id, status, reason)),
                expected,
                "status {status} reason {reason}"
            );
        }
    }

    #[test]
    fn a_wrong_short_or_missing_reply_is_unknown() {
        assert_eq!(
            outcome_of(|mut id| {
                id[0] ^= 1;
                reply(VERSION, &id, 0, 0)
            }),
            Outcome::Unknown,
            "wrong id"
        );
        for (status, reason) in [(0, 0), (1, 0), (2, 1), (2, 6)] {
            assert_eq!(
                outcome_of(move |_| reply(VERSION, &[0; ID_BYTES], status, reason)),
                Outcome::Unknown,
                "a zero id with status {status} reason {reason}"
            );
        }
        assert_eq!(
            outcome_of(|id| reply(2, &id, 0, 0)),
            Outcome::Unknown,
            "reply version"
        );
        assert_eq!(
            outcome_of(|id| {
                let mut short = reply(VERSION, &id, 0, 0);
                short.pop();
                short
            }),
            Outcome::Unknown,
            "short"
        );
        assert_eq!(
            outcome_of(|id| {
                let mut long = reply(VERSION, &id, 0, 0);
                long[3] += 1;
                long.push(0);
                long
            }),
            Outcome::Unknown,
            "length"
        );
        assert_eq!(outcome_of(|_| Vec::new()), Outcome::Unknown, "none");
    }

    #[test]
    fn a_client_that_never_answers_is_unknown_after_a_second() {
        let folder = Folder::new();
        let (release, released) = mpsc::channel::<()>();
        let client = listen(&folder, move |mut stream| {
            read_request(&mut stream);
            let _ = released.recv_timeout(Duration::from_secs(5));
        });

        let started = Instant::now();
        let outcome = send_to(&folder.socket(), "phrase", |_| true);
        let waited = started.elapsed();
        drop(release);
        client.join().unwrap();

        assert_eq!(outcome, Outcome::Unknown);
        assert!(
            waited >= Duration::from_millis(900) && waited < Duration::from_secs(3),
            "{waited:?}"
        );
    }

    #[test]
    fn a_peer_rejection_falls_back_whatever_its_id() {
        for id in [[0; ID_BYTES], [7; ID_BYTES]] {
            assert_eq!(
                outcome_of(move |_| reply(VERSION, &id, 2, 7)),
                Outcome::Fallback,
                "id {id:?}"
            );
        }
    }

    static SIGPIPES: AtomicU32 = AtomicU32::new(0);

    extern "C" fn count_sigpipe(_: libc::c_int) {
        SIGPIPES.fetch_add(1, Ordering::SeqCst);
    }

    /// The client refuses this Hen without reading. Its reply is in and its
    /// end closed before the first write, which therefore fails; a request
    /// larger than the socket buffer is cut off in the middle instead.
    #[test]
    fn a_peer_rejection_without_a_read_falls_back_and_raises_no_sigpipe() {
        // The test runner ignores SIGPIPE, which would hide one.
        // SAFETY: the handler only adds to an atomic.
        let previous = unsafe {
            libc::signal(
                libc::SIGPIPE,
                count_sigpipe as *const () as libc::sighandler_t,
            )
        };

        let folder = Folder::new();
        let (closed, was_closed) = mpsc::channel();
        let client = listen(&folder, move |mut stream| {
            stream
                .write_all(&reply(VERSION, &[0; ID_BYTES], 2, 7))
                .unwrap();
            drop(stream);
            closed.send(()).unwrap();
        });
        let before_the_write = send_to(&folder.socket(), "phrase", |_| {
            was_closed.recv().unwrap();
            true
        });
        client.join().unwrap();

        let folder = Folder::new();
        let client = listen(&folder, |mut stream| {
            thread::sleep(Duration::from_millis(100));
            stream
                .write_all(&reply(VERSION, &[0; ID_BYTES], 2, 7))
                .unwrap();
        });
        let mid_write = send_to(&folder.socket(), &"x".repeat(MAX_TEXT_BYTES), |_| true);
        client.join().unwrap();

        // SAFETY: the handler taken above.
        unsafe { libc::signal(libc::SIGPIPE, previous) };
        assert_eq!(before_the_write, Outcome::Fallback);
        assert_eq!(mid_write, Outcome::Fallback);
        assert_eq!(SIGPIPES.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_failed_write_with_no_reply_is_unknown() {
        let folder = Folder::new();
        let (closed, was_closed) = mpsc::channel();
        let client = listen(&folder, move |stream| {
            drop(stream);
            closed.send(()).unwrap();
        });

        let outcome = send_to(&folder.socket(), "phrase", |_| {
            was_closed.recv().unwrap();
            true
        });
        client.join().unwrap();

        assert_eq!(outcome, Outcome::Unknown);
    }

    #[test]
    fn a_missing_or_stale_socket_falls_back_unasked() {
        let folder = Folder::new();
        let never = |_: &UnixStream| panic!("nothing connected");
        assert_eq!(
            send_to(&folder.socket(), "phrase", never),
            Outcome::Fallback,
            "no socket"
        );

        drop(UnixListener::bind(folder.socket()).unwrap());
        assert!(folder.socket().exists());
        assert_eq!(
            send_to(&folder.socket(), "phrase", never),
            Outcome::Fallback,
            "refused"
        );

        assert_eq!(
            send_to(&folder.0.join("s".repeat(104)), "phrase", never),
            Outcome::Fallback,
            "a path no socket address holds"
        );
    }

    /// Everything the client received before Hen closed.
    fn received(mut stream: UnixStream) -> usize {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        bytes.len()
    }

    #[test]
    fn a_failed_peer_check_writes_nothing() {
        let folder = Folder::new();
        let client = listen(&folder, received);

        let outcome = send_to(&folder.socket(), "phrase", |_| false);

        assert_eq!(outcome, Outcome::Fallback);
        assert_eq!(client.join().unwrap(), 0);
    }

    /// The real check with the test binary as cargo builds it, ad-hoc signed:
    /// no team, so the channel stays unused. A binary signed for the ignored
    /// test below is its own AcuLux Client and passes instead.
    #[test]
    fn the_signature_check_refuses_another_process() {
        let folder = Folder::new();
        let client = listen(&folder, received);

        let outcome = send_to(&folder.socket(), "phrase", is_signed_client);

        assert_eq!(outcome, Outcome::Fallback);
        assert_eq!(client.join().unwrap(), 0);
    }

    /// The accepting side of the real check needs a signed test binary: run
    /// `codesign --force --sign <team identity> --identifier dev.acu-lux` on
    /// a copy of it, then this test with `--ignored`.
    #[test]
    #[ignore = "needs a test binary signed as dev.acu-lux"]
    fn the_signature_check_accepts_the_client_of_its_own_team() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        let stream = UnixStream::connect(folder.socket()).unwrap();
        let _accepted = listener.accept().unwrap();

        let team = own_team().expect("a signed test binary");

        assert!(is_signed_client(&stream));
        assert!(!peer_satisfies(
            &stream,
            &requirement("app.hen.dictation", team)
        ));
        assert!(!peer_satisfies(
            &stream,
            &requirement(CLIENT_BUNDLE_ID, "0000000000")
        ));
    }

    #[test]
    fn the_smallest_and_largest_texts_arrive_unchanged() {
        let largest = "я".repeat(MAX_TEXT_BYTES / 2) + "!";
        assert_eq!(largest.len(), MAX_TEXT_BYTES);
        for text in ["a".to_owned(), largest] {
            let folder = Folder::new();
            let client = listen(&folder, |mut stream| {
                let (id, text) = read_request(&mut stream);
                stream.write_all(&reply(VERSION, &id, 0, 0)).unwrap();
                text
            });

            let outcome = send_to(&folder.socket(), &text, |_| true);

            assert_eq!(outcome, Outcome::Accepted, "{} bytes", text.len());
            assert!(client.join().unwrap() == text.as_bytes(), "the text");
        }
    }

    #[test]
    fn an_empty_or_oversize_text_is_not_sent() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        listener.set_nonblocking(true).unwrap();
        for text in [String::new(), "x".repeat(MAX_TEXT_BYTES + 1)] {
            assert_eq!(
                send_to(&folder.socket(), &text, |_| true),
                Outcome::Fallback,
                "{} bytes",
                text.len()
            );
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            ErrorKind::WouldBlock,
            "nothing connected"
        );
    }
}
