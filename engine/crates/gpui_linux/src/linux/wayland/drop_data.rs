//! What a drag from another app brings, when it isn't files: a picture (from a browser, say),
//! a link or some text. Each is made a file in the session's runtime folder, so the window
//! takes it like any dropped file.

use std::path::PathBuf;

/// The file list type, which every file manager offers.
pub(crate) const URI_LIST: &str = "text/uri-list";

const PICTURES: [(&str, &str); 6] = [
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/webp", "webp"),
    ("image/gif", "gif"),
    ("image/avif", "avif"),
    ("image/bmp", "bmp"),
];

const TEXTS: [&str; 4] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING"];

/// What to read of an offer, besides its file list: a picture's type, or a text's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Whether it offers a file list (or links, the same type).
    pub uri_list: bool,
    pub picture: Option<String>,
    pub text: Option<String>,
}

impl Plan {
    pub fn of(mimes: &[String]) -> Self {
        let offers = |wanted: &str| mimes.iter().any(|mime| mime == wanted);
        Self {
            uri_list: offers(URI_LIST),
            picture: PICTURES.iter().find(|(mime, _)| offers(mime)).map(|(mime, _)| mime.to_string()),
            text: TEXTS.iter().find(|mime| offers(mime)).map(|mime| mime.to_string()),
        }
    }

    /// The type to tell the other app it's being taken as.
    pub fn main_type(&self) -> Option<&str> {
        if self.uri_list {
            Some(URI_LIST)
        } else {
            self.picture.as_deref().or(self.text.as_deref())
        }
    }
}

/// Lines of a URI list that aren't comments.
fn uris(list: &str) -> impl Iterator<Item = &str> {
    list.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// A web address's last part, as a file name, if it has one.
fn name_in(address: &str) -> Option<String> {
    let path = address.split(['?', '#']).next()?;
    let last = path.trim_end_matches('/').rsplit('/').next()?;
    let decoded = percent_decode(last);
    (!decoded.is_empty() && !address.ends_with('/') && decoded.contains('.')).then_some(decoded)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let Some(byte) = text.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).replace('/', "-")
}

/// A folder of its own in the runtime folder, for one drop's files.
fn drop_folder() -> std::io::Result<PathBuf> {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let folder = base.join("gpui-drops").join(format!(
        "{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Makes files of what was dropped, when it wasn't files: the picture (named as its web
/// address names it, else "Dropped picture"), else a link file for each web address, else the
/// text. Returns the files made.
pub(crate) fn materialize(
    plan: &Plan,
    uri_list: Option<&str>,
    picture: Option<&[u8]>,
    text: Option<&str>,
) -> std::io::Result<Vec<PathBuf>> {
    let addresses: Vec<&str> = uri_list
        .map(|list| uris(list).filter(|uri| uri.starts_with("http://") || uri.starts_with("https://")).collect())
        .unwrap_or_default();
    if let (Some(mime), Some(bytes)) = (plan.picture.as_deref(), picture.filter(|bytes| !bytes.is_empty())) {
        let extension = PICTURES.iter().find(|(known, _)| *known == mime).map_or("png", |(_, extension)| extension);
        let name = addresses
            .first()
            .and_then(|address| name_in(address))
            .unwrap_or_else(|| format!("Dropped picture.{extension}"));
        let file = drop_folder()?.join(name);
        std::fs::write(&file, bytes)?;
        return Ok(vec![file]);
    }
    if !addresses.is_empty() {
        let folder = drop_folder()?;
        let mut made = Vec::new();
        for (at, address) in addresses.iter().enumerate() {
            let host = address.split("://").nth(1).and_then(|rest| rest.split('/').next()).unwrap_or("Link");
            let name = if addresses.len() == 1 { format!("{host}.desktop") } else { format!("{host} {}.desktop", at + 1) };
            let file = folder.join(name);
            std::fs::write(
                &file,
                format!("[Desktop Entry]\nType=Link\nName={address}\nURL={address}\nIcon=text-html\n"),
            )?;
            made.push(file);
        }
        return Ok(made);
    }
    if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
        let file = drop_folder()?.join("Dropped text.txt");
        std::fs::write(&file, text)?;
        return Ok(vec![file]);
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mimes(list: &[&str]) -> Vec<String> {
        list.iter().map(|mime| mime.to_string()).collect()
    }

    #[test]
    fn what_to_take() {
        let plan = Plan::of(&mimes(&["text/x-moz-url", "text/uri-list", "image/png", "text/plain"]));
        assert_eq!(plan.picture.as_deref(), Some("image/png"));
        assert_eq!(plan.main_type(), Some(URI_LIST));
        assert_eq!(Plan::of(&mimes(&["UTF8_STRING"])).main_type(), Some("UTF8_STRING"));
        assert_eq!(Plan::of(&mimes(&["application/x-other"])).main_type(), None);
    }

    #[test]
    fn pictures_links_and_text_become_files() {
        let plan = Plan::of(&mimes(&["text/uri-list", "image/jpeg"]));
        let made = materialize(&plan, Some("https://example.com/cats/My%20Cat.jpg?size=2\n"), Some(b"jpeg"), None).unwrap();
        assert_eq!(made[0].file_name().unwrap(), "My Cat.jpg");
        assert_eq!(std::fs::read(&made[0]).unwrap(), b"jpeg");
        let plan = Plan::of(&mimes(&["text/uri-list"]));
        let made = materialize(&plan, Some("https://example.com/page\n"), None, None).unwrap();
        assert_eq!(made[0].file_name().unwrap(), "example.com.desktop");
        assert!(std::fs::read_to_string(&made[0]).unwrap().contains("URL=https://example.com/page"));
        let plan = Plan::of(&mimes(&["text/plain"]));
        let made = materialize(&plan, None, None, Some("hello")).unwrap();
        assert_eq!(std::fs::read_to_string(&made[0]).unwrap(), "hello");
        // Without a name in the address, a picture gets one.
        let plan = Plan::of(&mimes(&["image/png"]));
        let made = materialize(&plan, None, Some(b"png"), None).unwrap();
        assert_eq!(made[0].file_name().unwrap(), "Dropped picture.png");
    }
}
