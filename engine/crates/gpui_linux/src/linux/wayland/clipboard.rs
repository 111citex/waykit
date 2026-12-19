use std::{
    fs::File,
    io::{ErrorKind, Write},
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
    path::{Path, PathBuf},
};

use calloop::{LoopHandle, PostAction};
use filedescriptor::Pipe;
use strum::IntoEnumIterator;
use url::Url;
use wayland_client::{Connection, protocol::wl_data_offer::WlDataOffer};
use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1;

use crate::linux::{
    WaylandClientStatePtr,
    platform::{PIPE_READ_TIMEOUT, read_fd_with_timeout},
};
use gpui::{
    ClipboardEntry, ClipboardFileOperation, ClipboardItem, ExternalPaths, Image, ImageFormat, hash,
};

/// Text mime types that we'll offer to other programs.
pub(crate) const TEXT_MIME_TYPES: [&str; 3] =
    ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
pub(crate) const FILE_LIST_MIME_TYPE: &str = "text/uri-list";
/// What GNOME's file manager and its relatives put copied files under.
const GNOME_COPIED_FILES_MIME_TYPE: &str = "x-special/gnome-copied-files";
/// Holds `1` beside a file list when KDE's file manager cut it.
const KDE_CUT_MIME_TYPE: &str = "application/x-kde-cutselection";

/// Text mime types that we'll accept from other programs.
pub(crate) const ALLOWED_TEXT_MIME_TYPES: [&str; 2] = ["text/plain;charset=utf-8", "UTF8_STRING"];

/// The mime types to offer other programs for `item`, richest first.
pub(crate) fn offered_mime_types(item: &ClipboardItem) -> Vec<&'static str> {
    let mut mime_types = Vec::new();
    if !file_urls(item).is_empty() {
        mime_types.extend([FILE_LIST_MIME_TYPE, GNOME_COPIED_FILES_MIME_TYPE]);
        if item.file_operation == ClipboardFileOperation::Cut {
            mime_types.push(KDE_CUT_MIME_TYPE);
        }
    }
    for entry in item.entries() {
        if let ClipboardEntry::Image(image) = entry
            && !mime_types.contains(&image.format.mime_type())
        {
            mime_types.push(image.format.mime_type());
        }
    }
    if plain_text(item).is_some() {
        mime_types.extend(TEXT_MIME_TYPES);
    }
    mime_types
}

/// What to send a program that asks for `item` as `mime_type`.
fn bytes_for_mime_type(item: &ClipboardItem, mime_type: &str) -> Option<Vec<u8>> {
    if TEXT_MIME_TYPES.contains(&mime_type) {
        return plain_text(item).map(String::into_bytes);
    }
    if mime_type == KDE_CUT_MIME_TYPE {
        let cut = item.file_operation == ClipboardFileOperation::Cut && !file_urls(item).is_empty();
        return cut.then(|| b"1".to_vec());
    }
    if mime_type == FILE_LIST_MIME_TYPE || mime_type == GNOME_COPIED_FILES_MIME_TYPE {
        let urls = file_urls(item);
        if urls.is_empty() {
            return None;
        }
        return Some(if mime_type == FILE_LIST_MIME_TYPE {
            urls.iter()
                .flat_map(|url| [url.as_str(), "\r\n"])
                .collect::<String>()
                .into_bytes()
        } else {
            let urls = urls.iter().map(Url::as_str).collect::<Vec<_>>();
            let operation = match item.file_operation {
                ClipboardFileOperation::Copy => "copy",
                ClipboardFileOperation::Cut => "cut",
            };
            format!("{operation}\n{}", urls.join("\n")).into_bytes()
        });
    }
    item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::Image(image) if image.format.mime_type() == mime_type => {
            Some(image.bytes.clone())
        }
        _ => None,
    })
}

fn paths(item: &ClipboardItem) -> impl Iterator<Item = &Path> {
    item.entries().iter().flat_map(|entry| {
        let paths = match entry {
            ClipboardEntry::ExternalPaths(paths) => paths.paths(),
            _ => &[],
        };
        paths.iter().map(PathBuf::as_path)
    })
}

fn file_urls(item: &ClipboardItem) -> Vec<Url> {
    paths(item)
        .filter_map(|path| Url::from_file_path(path).ok())
        .collect()
}

/// The text in `item`, or its paths with one on each line.
fn plain_text(item: &ClipboardItem) -> Option<String> {
    let has_text = item
        .entries()
        .iter()
        .any(|entry| matches!(entry, ClipboardEntry::String(text) if !text.text().is_empty()));
    if has_text {
        return item.text();
    }
    let paths = paths(item)
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>();
    (!paths.is_empty()).then(|| paths.join("\n"))
}

/// The local files in a `text/uri-list`. Skips its comments and links to anything else.
fn parse_file_list(list: &str) -> Vec<PathBuf> {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| Url::parse(line).ok())
        .filter(|url| url.scheme() == "file")
        .filter_map(|url| url.to_file_path().ok())
        .collect()
}

/// Whether files were cut, from what GNOME's and KDE's file managers put beside them.
fn file_operation(gnome: Option<&[u8]>, kde: Option<&[u8]>) -> ClipboardFileOperation {
    let gnome_cut = gnome
        .and_then(|bytes| bytes.split(|byte| *byte == b'\n').next())
        .is_some_and(|line| line.trim_ascii() == b"cut");
    let kde_cut = kde.is_some_and(|bytes| bytes.trim_ascii() == b"1");
    if gnome_cut || kde_cut {
        ClipboardFileOperation::Cut
    } else {
        ClipboardFileOperation::Copy
    }
}

pub(crate) struct Clipboard {
    connection: Connection,
    loop_handle: LoopHandle<'static, WaylandClientStatePtr>,
    self_mime: String,

    // Internal clipboard
    contents: Option<ClipboardItem>,
    primary_contents: Option<ClipboardItem>,

    // External clipboard
    cached_read: Option<ClipboardItem>,
    current_offer: Option<DataOffer<WlDataOffer>>,
    cached_primary_read: Option<ClipboardItem>,
    current_primary_offer: Option<DataOffer<ZwpPrimarySelectionOfferV1>>,
}

pub(crate) trait ReceiveData {
    fn receive_data(&self, mime_type: String, fd: BorrowedFd<'_>);
}

impl ReceiveData for WlDataOffer {
    fn receive_data(&self, mime_type: String, fd: BorrowedFd<'_>) {
        self.receive(mime_type, fd);
    }
}

impl ReceiveData for ZwpPrimarySelectionOfferV1 {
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
        Self {
            inner: offer,
            mime_types: Vec::new(),
        }
    }

    pub fn add_mime_type(&mut self, mime_type: String) {
        self.mime_types.push(mime_type)
    }

    /// The types the other app offers it as.
    pub fn mime_types(&self) -> &[String] {
        &self.mime_types
    }

    fn has_mime_type(&self, mime_type: &str) -> bool {
        self.mime_types.iter().any(|t| t == mime_type)
    }

    fn read_bytes(&self, connection: &Connection, mime_type: &str) -> Option<Vec<u8>> {
        let pipe = Pipe::new().unwrap();
        self.inner.receive_data(mime_type.to_string(), unsafe {
            BorrowedFd::borrow_raw(pipe.write.as_raw_fd())
        });
        let fd = pipe.read;
        drop(pipe.write);

        connection.flush().unwrap();

        match read_fd_with_timeout(fd, PIPE_READ_TIMEOUT) {
            Ok(bytes) => Some(bytes),
            Err(err) => {
                log::error!("error reading clipboard pipe: {err:?}");
                None
            }
        }
    }

    fn read_if_offered(&self, connection: &Connection, mime_type: &str) -> Option<Vec<u8>> {
        self.has_mime_type(mime_type)
            .then(|| self.read_bytes(connection, mime_type))
            .flatten()
    }

    fn read_text(&self, connection: &Connection) -> Option<ClipboardItem> {
        let mime_type = self.mime_types.iter().find(|&mime_type| {
            ALLOWED_TEXT_MIME_TYPES
                .iter()
                .any(|&allowed| allowed == mime_type)
        })?;
        let bytes = self.read_bytes(connection, mime_type)?;
        let text_content = match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(e) => {
                log::error!("Failed to convert clipboard content to UTF-8: {}", e);
                return None;
            }
        };

        // Normalize the text to unix line endings, otherwise
        // copying from eg: firefox inserts a lot of blank
        // lines, and that is super annoying.
        let result = text_content.replace("\r\n", "\n");
        Some(ClipboardItem::new_string(result))
    }

    /// Copied files, along with the text offered for them, if any.
    fn read_files(&self, connection: &Connection) -> Option<ClipboardItem> {
        if !self.has_mime_type(FILE_LIST_MIME_TYPE) {
            return None;
        }
        let bytes = self.read_bytes(connection, FILE_LIST_MIME_TYPE)?;
        let paths = parse_file_list(&String::from_utf8_lossy(&bytes));
        if paths.is_empty() {
            return None;
        }
        let mut entries = vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            paths.into_iter().collect(),
        ))];
        if let Some(text) = self.read_text(connection) {
            entries.extend(text.into_entries());
        }
        let file_operation = file_operation(
            self.read_if_offered(connection, GNOME_COPIED_FILES_MIME_TYPE)
                .as_deref(),
            self.read_if_offered(connection, KDE_CUT_MIME_TYPE)
                .as_deref(),
        );
        Some(ClipboardItem {
            entries,
            file_operation,
        })
    }

    fn read_image(&self, connection: &Connection) -> Option<ClipboardItem> {
        for format in ImageFormat::iter() {
            let mime_type = format.mime_type();
            if !self.has_mime_type(mime_type) {
                continue;
            }

            if let Some(bytes) = self.read_bytes(connection, mime_type) {
                let id = hash(&bytes);
                return Some(ClipboardItem {
                    entries: vec![ClipboardEntry::Image(Image { format, bytes, id })],
                    ..ClipboardItem::default()
                });
            }
        }
        None
    }
}

impl Clipboard {
    pub fn new(
        connection: Connection,
        loop_handle: LoopHandle<'static, WaylandClientStatePtr>,
    ) -> Self {
        Self {
            connection,
            loop_handle,
            self_mime: format!("pid/{}", std::process::id()),

            contents: None,
            primary_contents: None,

            cached_read: None,
            current_offer: None,
            cached_primary_read: None,
            current_primary_offer: None,
        }
    }

    pub fn set(&mut self, item: ClipboardItem) {
        self.contents = Some(item);
    }

    pub fn set_primary(&mut self, item: ClipboardItem) {
        self.primary_contents = Some(item);
    }

    pub fn set_offer(&mut self, data_offer: Option<DataOffer<WlDataOffer>>) {
        self.cached_read = None;
        self.current_offer = data_offer;
    }

    pub fn set_primary_offer(&mut self, data_offer: Option<DataOffer<ZwpPrimarySelectionOfferV1>>) {
        self.cached_primary_read = None;
        self.current_primary_offer = data_offer;
    }

    pub fn self_mime(&self) -> String {
        self.self_mime.clone()
    }

    pub fn send(&self, mime_type: String, fd: OwnedFd) {
        if let Some(bytes) = self
            .contents
            .as_ref()
            .and_then(|contents| bytes_for_mime_type(contents, &mime_type))
        {
            self.send_bytes(fd, bytes);
        }
    }

    pub fn send_primary(&self, mime_type: String, fd: OwnedFd) {
        if let Some(bytes) = self
            .primary_contents
            .as_ref()
            .and_then(|contents| bytes_for_mime_type(contents, &mime_type))
        {
            self.send_bytes(fd, bytes);
        }
    }

    pub fn read(&mut self) -> Option<ClipboardItem> {
        let offer = self.current_offer.as_ref()?;
        if let Some(cached) = self.cached_read.clone() {
            return Some(cached);
        }

        if offer.has_mime_type(&self.self_mime) {
            return self.contents.clone();
        }

        let item = offer
            .read_files(&self.connection)
            .or_else(|| offer.read_text(&self.connection))
            .or_else(|| offer.read_image(&self.connection))?;

        self.cached_read = Some(item.clone());
        Some(item)
    }

    pub fn read_primary(&mut self) -> Option<ClipboardItem> {
        let offer = self.current_primary_offer.as_ref()?;
        if let Some(cached) = self.cached_primary_read.clone() {
            return Some(cached);
        }

        if offer.has_mime_type(&self.self_mime) {
            return self.primary_contents.clone();
        }

        let item = offer
            .read_files(&self.connection)
            .or_else(|| offer.read_text(&self.connection))
            .or_else(|| offer.read_image(&self.connection))?;

        self.cached_primary_read = Some(item.clone());
        Some(item)
    }

    pub fn send_bytes(&self, fd: OwnedFd, bytes: Vec<u8>) {
        // A blocking write of more than the pipe holds, such as an image, would freeze the app
        // until the other program has read it.
        if let Err(err) = set_non_blocking(&fd) {
            log::error!("failed to make clipboard pipe non-blocking: {err}");
            return;
        }
        let mut written = 0;
        self.loop_handle
            .insert_source(
                calloop::generic::Generic::new(
                    File::from(fd),
                    calloop::Interest::WRITE,
                    calloop::Mode::Level,
                ),
                move |_, file, _| {
                    let file = unsafe { file.get_mut() };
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
                            Err(err) if err.kind() == ErrorKind::Interrupted => {}
                            Err(_) => break Ok(PostAction::Remove),
                        }
                    }
                },
            )
            .unwrap();
    }
}

fn set_non_blocking(fd: &OwnedFd) -> std::io::Result<()> {
    // SAFETY: `fd` is open for both calls, which only read and set its status flags.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags == -1 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == -1
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> ClipboardEntry {
        ClipboardEntry::ExternalPaths(ExternalPaths(paths.iter().map(PathBuf::from).collect()))
    }

    fn item(entries: impl IntoIterator<Item = ClipboardEntry>) -> ClipboardItem {
        ClipboardItem {
            entries: entries.into_iter().collect(),
            ..ClipboardItem::default()
        }
    }

    fn sent(item: &ClipboardItem, mime_type: &str) -> Option<String> {
        bytes_for_mime_type(item, mime_type).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn text_is_offered_only_as_text() {
        let item = ClipboardItem::new_string("hello".into());
        assert_eq!(offered_mime_types(&item), TEXT_MIME_TYPES);
        assert_eq!(sent(&item, "text/plain").unwrap(), "hello");
        assert_eq!(sent(&item, "image/png"), None);
        assert_eq!(sent(&item, FILE_LIST_MIME_TYPE), None);
    }

    #[test]
    fn image_is_offered_in_its_own_format() {
        let bytes = vec![0x89, b'P', 0, 255];
        let image = Image::from_bytes(ImageFormat::Png, bytes.clone());
        let item = ClipboardItem::new_image(&image);
        assert_eq!(offered_mime_types(&item), ["image/png"]);
        assert_eq!(bytes_for_mime_type(&item, "image/png"), Some(bytes));
        assert_eq!(bytes_for_mime_type(&item, "image/jpeg"), None);
        assert_eq!(bytes_for_mime_type(&item, "text/plain"), None);
    }

    #[test]
    fn files_are_offered_as_lists_and_text() {
        let item = item([files(&["/tmp/a b.txt", "/tmp/ملف"])]);
        assert_eq!(
            offered_mime_types(&item)[..2],
            [FILE_LIST_MIME_TYPE, GNOME_COPIED_FILES_MIME_TYPE]
        );
        assert_eq!(
            sent(&item, FILE_LIST_MIME_TYPE).unwrap(),
            "file:///tmp/a%20b.txt\r\nfile:///tmp/%D9%85%D9%84%D9%81\r\n"
        );
        assert_eq!(
            sent(&item, GNOME_COPIED_FILES_MIME_TYPE).unwrap(),
            "copy\nfile:///tmp/a%20b.txt\nfile:///tmp/%D9%85%D9%84%D9%81"
        );
        assert_eq!(sent(&item, "text/plain").unwrap(), "/tmp/a b.txt\n/tmp/ملف");
    }

    #[test]
    fn cut_files_say_so_to_gnome_and_kde() {
        let mut item = item([files(&["/tmp/a"])]);
        assert!(!offered_mime_types(&item).contains(&KDE_CUT_MIME_TYPE));
        assert_eq!(sent(&item, KDE_CUT_MIME_TYPE), None);

        item.file_operation = ClipboardFileOperation::Cut;
        assert!(offered_mime_types(&item).contains(&KDE_CUT_MIME_TYPE));
        assert_eq!(sent(&item, KDE_CUT_MIME_TYPE).unwrap(), "1");
        assert_eq!(
            sent(&item, GNOME_COPIED_FILES_MIME_TYPE).unwrap(),
            "cut\nfile:///tmp/a"
        );
    }

    #[test]
    fn cut_is_recognized_from_gnome_and_kde() {
        use ClipboardFileOperation::{Copy, Cut};
        assert_eq!(file_operation(None, None), Copy);
        assert_eq!(
            file_operation(Some(b"copy\nfile:///tmp/cut"), Some(b"0")),
            Copy
        );
        assert_eq!(file_operation(Some(b"cut\nfile:///tmp/a"), None), Cut);
        assert_eq!(file_operation(None, Some(b"1")), Cut);
    }

    #[test]
    fn one_item_can_be_a_file_an_image_and_text() {
        let image = Image::from_bytes(ImageFormat::Jpeg, vec![1, 2]);
        let item = item([
            files(&["/tmp/photo.jpg"]),
            image.into(),
            "a photo".to_string().into(),
        ]);
        let mut expected = vec![
            FILE_LIST_MIME_TYPE,
            GNOME_COPIED_FILES_MIME_TYPE,
            "image/jpeg",
        ];
        expected.extend(TEXT_MIME_TYPES);
        assert_eq!(offered_mime_types(&item), expected);
        assert_eq!(bytes_for_mime_type(&item, "image/jpeg"), Some(vec![1, 2]));
        assert_eq!(sent(&item, "text/plain").unwrap(), "a photo");
    }

    #[test]
    fn empty_items_offer_nothing() {
        assert!(offered_mime_types(&item([])).is_empty());
        assert!(offered_mime_types(&item([files(&[])])).is_empty());
    }

    #[test]
    fn file_list_skips_comments_and_links() {
        let list = "# comment\r\nfile:///tmp/a%20b.txt\r\n\r\nhttps://example.com/x\r\nnot a url\r\nfile:///tmp/%D9%85%D9%84%D9%81\r\n";
        assert_eq!(
            parse_file_list(list),
            [PathBuf::from("/tmp/a b.txt"), PathBuf::from("/tmp/ملف")]
        );
    }

    #[test]
    fn full_pipe_does_not_block() {
        let pipe = Pipe::new().unwrap();
        let write = unsafe { BorrowedFd::borrow_raw(pipe.write.as_raw_fd()) }
            .try_clone_to_owned()
            .unwrap();
        set_non_blocking(&write).unwrap();
        let mut file = File::from(write);
        let error = file.write_all(&vec![0; 16 << 20]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::WouldBlock);
    }
}
