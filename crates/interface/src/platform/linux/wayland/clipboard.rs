use std::{
    fs::File,
    io::{ErrorKind, Write},
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
};

use calloop::{LoopHandle, PostAction};
use filedescriptor::Pipe;
use wayland_client::{
    Connection,
    protocol::{wl_data_offer::WlDataOffer, wl_data_source::WlDataSource},
};

use crate::{
    ClipboardItem, WaylandClientStatePtr,
    clipboard::{ReadError, Withdrawal, Written},
};

/// Text mime types that we'll offer to other programs.
pub(crate) use crate::clipboard::TEXT_TYPES as TEXT_MIME_TYPES;
pub(crate) const FILE_LIST_MIME_TYPE: &str = "text/uri-list";

pub(crate) struct Clipboard {
    connection: Connection,
    loop_handle: LoopHandle<'static, WaylandClientStatePtr>,
    self_mime: String,

    // Internal clipboard
    selection: Option<Selection>,

    // External clipboard
    cached_read: Option<ClipboardItem>,
    current_offer: Option<DataOffer<WlDataOffer>>,
}

struct Selection {
    source: WlDataSource,
    copy: Written,
}

pub(crate) trait ReceiveData {
    fn receive_data(&self, mime_type: String, fd: BorrowedFd<'_>);
}

impl ReceiveData for WlDataOffer {
    fn receive_data(&self, mime_type: String, fd: BorrowedFd<'_>) {
        self.receive(mime_type, fd);
    }
}

#[derive(Clone, Debug)]
/// Wrapper for `WlDataOffer` and `ZwpPrimarySelectionOfferV1`, used to help track mime types.
pub(crate) struct DataOffer<T: ReceiveData> {
    pub inner: T,
    mime_types: Vec<String>,
}

impl<T: ReceiveData> DataOffer<T> {
    pub fn new(offer: T) -> Self {
        Self { inner: offer, mime_types: Vec::new() }
    }

    pub fn add_mime_type(&mut self, mime_type: String) {
        self.mime_types.push(mime_type)
    }

    /// Olo: the types it's offered as.
    pub fn mime_types(&self) -> &[String] {
        &self.mime_types
    }

    fn has_mime_type(&self, mime_type: &str) -> bool {
        self.mime_types.iter().any(|t| t == mime_type)
    }
}

impl Clipboard {
    pub fn new(connection: Connection, loop_handle: LoopHandle<'static, WaylandClientStatePtr>) -> Self {
        Self { connection, loop_handle, self_mime: format!("pid/{}", std::process::id()), selection: None, cached_read: None, current_offer: None }
    }

    pub fn set(&mut self, source: WlDataSource, copy: Written) {
        self.selection = Some(Selection { source, copy });
    }

    pub fn has_source(&self) -> bool {
        self.selection.is_some()
    }

    fn item(&self) -> Option<&ClipboardItem> {
        self.selection.as_ref().map(|selection| &selection.copy.item)
    }

    pub fn set_offer(&mut self, data_offer: Option<DataOffer<WlDataOffer>>) {
        self.cached_read = None;
        self.current_offer = data_offer;
    }

    pub fn self_mime(&self) -> String {
        self.self_mime.clone()
    }

    fn offered_by_us(&self) -> bool {
        self.current_offer.as_ref().is_some_and(|offer| offer.has_mime_type(&self.self_mime))
    }

    pub fn own(&self) -> Option<Written> {
        self.selection.as_ref().filter(|_| self.offered_by_us()).map(|selection| selection.copy.clone())
    }

    pub fn withdraw(&mut self, which: &Withdrawal, lingering: bool, clear_selection: impl FnOnce() -> bool) -> bool {
        if self.selection.as_ref().is_none_or(|selection| !which.matches(&selection.copy)) {
            return false;
        }
        // A write ID names the source even before Wayland sends its offer.
        // Destroying that source leaves a newer owner's selection alone.
        if let Withdrawal::Item(_) = which {
            // Once the last window closes, the compositor no longer sends us offers.
            if !lingering && !self.offered_by_us() {
                return false;
            }
            if !clear_selection() {
                return false;
            }
        }
        self.forget();
        true
    }

    /// Takes away this program's current copy and destroys its source.
    fn forget(&mut self) {
        if let Some(selection) = self.selection.take() {
            selection.source.destroy();
        }
        self.cached_read = None;
    }

    /// Retires the cancelled source and says whether it was the current copy.
    pub fn cancelled(&mut self, source: &WlDataSource) -> bool {
        if self.selection.as_ref().is_some_and(|selection| &selection.source == source) {
            self.forget();
            true
        } else {
            source.destroy();
            false
        }
    }

    pub fn send(&self, source: &WlDataSource, mime_type: String, fd: OwnedFd) {
        // After a replacement, a pending Send for the old source closes its pipe.
        let selection = self.selection.as_ref().filter(|selection| &selection.source == source);
        if let Some(bytes) = selection.and_then(|selection| selection.copy.item.bytes_for(&mime_type)) {
            self.send_internal(fd, bytes);
        }
    }

    /// Olo: the types what's on the clipboard is offered as (ours: what
    /// we put on it).
    pub fn types(&self) -> Vec<String> {
        let Some(offer) = self.current_offer.as_ref() else {
            return Vec::new();
        };
        if offer.has_mime_type(&self.self_mime) {
            return self.item().map(|c| c.mime_types(&TEXT_MIME_TYPES)).unwrap_or_default();
        }
        offer.mime_types().iter().filter(|t| !t.starts_with("pid/")).cloned().collect()
    }

    /// Olo: asks for the clipboard as `mime`: ours at once, else a read
    /// of the pipe the other program writes it to, for a worker (a
    /// program that never finishes writing is given up on after a few
    /// seconds, not waited for on the UI thread).
    pub fn receive(&self, mime: &str, max_bytes: usize) -> Option<crate::ClipboardReceipt> {
        let offer = self.current_offer.as_ref()?;
        if offer.has_mime_type(&self.self_mime) {
            return Some(crate::ClipboardReceipt::Ready(self.item()?.bytes_for_at_most(mime, max_bytes)));
        }
        if !offer.has_mime_type(mime) {
            return None;
        }
        let pipe = Pipe::new().ok()?;
        offer.inner.receive_data(mime.to_string(), unsafe { BorrowedFd::borrow_raw(pipe.write.as_raw_fd()) });
        drop(pipe.write);
        self.connection.flush().ok()?;
        let read = pipe.read;
        Some(crate::ClipboardReceipt::Read(Box::new(move || read_within(read, std::time::Duration::from_secs(5), max_bytes))))
    }

    /// Olo: writes `bytes` to `fd` as the event loop can (a drag's data).
    pub fn send_bytes(&self, fd: OwnedFd, bytes: Vec<u8>) {
        self.send_internal(fd, bytes);
    }

    fn send_internal(&self, fd: OwnedFd, bytes: Vec<u8>) {
        let mut written = 0;
        self.loop_handle
            .insert_source(calloop::generic::Generic::new(File::from(fd), calloop::Interest::WRITE, calloop::Mode::Level), move |_, file, _| {
                let mut file = unsafe { file.get_mut() };
                loop {
                    match file.write(&bytes[written..]) {
                        Ok(n) if written + n == bytes.len() => {
                            written += n;
                            break Ok(PostAction::Remove);
                        }
                        Ok(n) => written += n,
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {
                            break Ok(PostAction::Continue);
                        }
                        Err(_) => break Ok(PostAction::Remove),
                    }
                }
            })
            .unwrap();
    }
}

/// Olo: all of what's written to `fd` until it's closed, unless that takes
/// longer than `limit` or sends more than `max_bytes`.
fn read_within(mut fd: filedescriptor::FileDescriptor, limit: std::time::Duration, max_bytes: usize) -> crate::clipboard::Transfer {
    use std::io::Read as _;
    let deadline = std::time::Instant::now() + limit;
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let left = deadline.checked_duration_since(std::time::Instant::now()).ok_or(ReadError::Unavailable)?;
        let mut poll = [filedescriptor::pollfd { fd: fd.as_raw_fd(), events: filedescriptor::POLLIN, revents: 0 }];
        if filedescriptor::poll(&mut poll, Some(left)).map_err(|_| ReadError::Unavailable)? == 0 {
            return Err(ReadError::Unavailable);
        }
        match fd.read(&mut buf) {
            Ok(0) => return Ok(out),
            Ok(n) if n <= max_bytes - out.len() => out.extend_from_slice(&buf[..n]),
            Ok(_) => return Err(ReadError::TooLarge),
            Err(e) if e.kind() == ErrorKind::Interrupted || e.kind() == ErrorKind::WouldBlock => {}
            Err(_) => return Err(ReadError::Unavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read as _, os::unix::net::UnixStream, time::Duration};
    use wayland_client::{Proxy as _, protocol::wl_data_device_manager::WlDataDeviceManager};

    struct Fixture {
        clipboard: Clipboard,
        event_loop: calloop::EventLoop<'static, WaylandClientStatePtr>,
        sources: [WlDataSource; 2],
        _peer: UnixStream,
    }

    impl Fixture {
        fn new() -> Self {
            let (socket, peer) = UnixStream::pair().unwrap();
            let connection = Connection::from_socket(socket).unwrap();
            let queue = connection.new_event_queue::<WaylandClientStatePtr>();
            let handle = queue.handle();
            let registry = connection.display().get_registry(&handle, ());
            let manager: WlDataDeviceManager = registry.bind(1, 3, &handle, ());
            let sources = [manager.create_data_source(&handle, ()), manager.create_data_source(&handle, ())];
            let event_loop = calloop::EventLoop::try_new().unwrap();
            let clipboard = Clipboard::new(connection, event_loop.handle());
            Self { clipboard, event_loop, sources, _peer: peer }
        }

        fn offer(&mut self, ours: bool) {
            let queue = self.clipboard.connection.new_event_queue::<WaylandClientStatePtr>();
            let handle = queue.handle();
            let registry = self.clipboard.connection.display().get_registry(&handle, ());
            let incoming: WlDataOffer = registry.bind(2, 3, &handle, ());
            let mut offer = DataOffer::new(incoming);
            offer.add_mime_type("text/plain".into());
            if ours {
                offer.add_mime_type(self.clipboard.self_mime());
            }
            self.clipboard.set_offer(Some(offer));
        }

        fn expire(&mut self, timer: &Withdrawal, lingering: bool) -> bool {
            self.clipboard.withdraw(timer, lingering, || panic!("a timer tried to clear the whole selection"))
        }

        fn ask(&self, source: &WlDataSource) -> UnixStream {
            let (reader, writer) = UnixStream::pair().unwrap();
            reader.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            self.clipboard.send(source, "text/plain".into(), writer.into());
            reader
        }

        fn dispatch(&mut self) {
            self.event_loop.dispatch(Duration::from_secs(1), &mut WaylandClientStatePtr::detached()).unwrap();
        }
    }

    fn read(mut reader: UnixStream) -> Vec<u8> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn a_late_send_closes_while_the_original_write_and_current_source_keep_their_bytes() {
        let mut fixture = Fixture::new();
        let [first, second] = fixture.sources.clone();

        fixture.clipboard.set(first.clone(), Written::new(ClipboardItem::new_string("first copy".into())));
        let queued = fixture.ask(&first);
        fixture.clipboard.set(second.clone(), Written::new(ClipboardItem::new_string("second copy".into())));
        let late = fixture.ask(&first);
        assert!(!fixture.clipboard.cancelled(&first));
        assert!(fixture.clipboard.has_source());
        let current = fixture.ask(&second);
        fixture.dispatch();

        assert_eq!(read(queued), b"first copy");
        assert_eq!(read(current), b"second copy");
        assert_eq!(read(late), b"", "the old source served a different copy");
        assert!(fixture.clipboard.cancelled(&second));
        assert!(!fixture.clipboard.has_source());
        assert!(read(fixture.ask(&second)).is_empty());
    }

    fn copy_secret(clipboard: &mut Clipboard, source: WlDataSource) -> Withdrawal {
        let item = ClipboardItem::new_string("example code".into()).and_data("x-kde-passwordManagerHint", &b"secret"[..]);
        let copy = Written::new(item);
        let timer = Withdrawal::Write(copy.id);
        clipboard.set(source, copy);
        timer
    }

    #[test]
    fn expiry_before_the_first_offer_retires_the_source_even_if_the_offer_arrives_late() {
        let mut fixture = Fixture::new();
        let source = fixture.sources[0].clone();
        let timer = copy_secret(&mut fixture.clipboard, source.clone());
        assert!(fixture.expire(&timer, false), "expiry waited for the first offer");
        assert!(!source.is_alive());

        fixture.offer(true);
        assert!(fixture.clipboard.own().is_none());
        assert!(fixture.clipboard.types().is_empty());
        assert!(fixture.clipboard.receive("text/plain", 1024).is_none());
        assert!(read(fixture.ask(&source)).is_empty());
    }

    #[test]
    fn expiry_retires_our_source_and_leaves_a_foreign_offer_alone() {
        let mut fixture = Fixture::new();
        let source = fixture.sources[0].clone();
        let timer = copy_secret(&mut fixture.clipboard, source.clone());
        fixture.offer(false);
        assert!(fixture.expire(&timer, false), "the foreign offer kept our source alive");
        assert!(!source.is_alive());
        assert_eq!(fixture.clipboard.types(), ["text/plain"]);
        assert!(read(fixture.ask(&source)).is_empty());
    }

    #[test]
    fn an_older_timer_cannot_withdraw_an_identical_secret_copied_again() {
        for lingering in [false, true] {
            let mut fixture = Fixture::new();
            let [first, second] = fixture.sources.clone();
            let earlier = copy_secret(&mut fixture.clipboard, first);
            let later = copy_secret(&mut fixture.clipboard, second.clone());
            assert!(!fixture.expire(&earlier, lingering), "the first timer claimed the second copy");
            if !lingering {
                fixture.offer(true);
                assert!(!fixture.expire(&earlier, false));
            }
            assert!(second.is_alive());
            let current = fixture.ask(&second);
            fixture.dispatch();
            assert_eq!(read(current), b"example code");
            assert!(fixture.expire(&later, lingering));
            assert!(!second.is_alive());
        }
    }

    #[test]
    fn withdrawing_by_item_still_requires_our_offer_unless_lingering() {
        for lingering in [false, true] {
            let mut fixture = Fixture::new();
            let source = fixture.sources[0].clone();
            let item = ClipboardItem::new_string("copy to withdraw".into());
            fixture.clipboard.set(source.clone(), Written::new(item.clone()));
            let matching = Withdrawal::Item(item);
            let other = Withdrawal::Item(ClipboardItem::new_string("another copy".into()));
            if !lingering {
                assert!(!fixture.clipboard.withdraw(&matching, false, || panic!("no offer")));
                fixture.offer(false);
                assert!(!fixture.clipboard.withdraw(&matching, false, || panic!("foreign offer")));
                fixture.offer(true);
            }
            assert!(!fixture.clipboard.withdraw(&other, lingering, || panic!("wrong item")));
            assert!(!fixture.clipboard.withdraw(&matching, lingering, || false));
            assert!(source.is_alive());
            assert!(fixture.clipboard.withdraw(&matching, lingering, || true));
            assert!(!source.is_alive());
            assert!(!fixture.clipboard.has_source());
            assert!(!fixture.clipboard.withdraw(&matching, lingering, || panic!("already withdrawn")));
            assert!(read(fixture.ask(&source)).is_empty());
        }
    }

    #[test]
    fn an_offer_larger_than_the_ceiling_is_rejected() {
        for (bytes, expected) in [(&b"four"[..], Ok(b"four".to_vec())), (&b"five!"[..], Err(ReadError::TooLarge))] {
            let own = ClipboardItem::new_data("image/png", bytes);
            assert_eq!(own.bytes_for_at_most("image/png", 4), expected);
            let mut pipe = Pipe::new().unwrap();
            pipe.write.write_all(bytes).unwrap();
            drop(pipe.write);
            let hang_guard = std::time::Duration::from_secs(75);
            assert_eq!(read_within(pipe.read, hang_guard, 4), expected);
        }
    }
}
