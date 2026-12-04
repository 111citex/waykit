//! Reads files out of GResource bundles, which themes are often packed in.
//!
//! The file may be anything, so that every offset in it is checked.

use std::io::Read as _;

/// More than any stylesheet has.
const MOST_BYTES: u64 = 16 << 20;
const COMPRESSED: u32 = 1;
const ITEM: usize = 24;

fn number(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The file at `path` in `bundle`.
pub(super) fn read(bundle: &[u8], path: &str) -> Option<Vec<u8>> {
    if bundle.get(..8)? != b"GVariant" {
        return None;
    }
    let table = bundle.get(number(bundle, 16)? as usize..number(bundle, 20)? as usize)?;
    let bloom_words = (number(table, 0)? & 0x07ff_ffff) as usize;
    let buckets = number(table, 4)? as usize;
    let first = 8 + (bloom_words.checked_add(buckets)?).checked_mul(4)?;
    let items = table.get(first..)?;
    let count = items.len() / ITEM;

    let key = |ix: usize| -> Option<&[u8]> {
        let item = items.get(ix * ITEM..(ix + 1) * ITEM)?;
        let start = number(item, 8)? as usize;
        let length = u16::from_le_bytes([item[12], item[13]]) as usize;
        bundle.get(start..start.checked_add(length)?)
    };
    let is_named = |mut ix: usize| -> Option<bool> {
        let mut rest = path.as_bytes();
        // Each part's parent comes before it in the path. A loop of parents runs out of path.
        for _ in 0..64 {
            let part = key(ix)?;
            let Some(left) = rest.strip_suffix(part) else {
                return Some(false);
            };
            rest = left;
            let parent = number(items, ix * ITEM + 4)? as usize;
            if parent >= count {
                return Some(rest.is_empty());
            }
            ix = parent;
        }
        Some(false)
    };
    let ix =
        (0..count).find(|ix| items[ix * ITEM + 14] == b'v' && is_named(*ix).unwrap_or(false))?;
    let value = bundle
        .get(number(items, ix * ITEM + 16)? as usize..number(items, ix * ITEM + 20)? as usize)?;
    let value = value.strip_suffix(b"\0(uuay)")?;
    let size = u64::from(number(value, 0)?).min(MOST_BYTES);
    let data = value.get(8..)?;
    if number(value, 4)? & COMPRESSED == 0 {
        return Some(data.get(..size as usize)?.to_vec());
    }
    let mut file = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(size)
        .read_to_end(&mut file)
        .ok()?;
    Some(file)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Write as _;

    /// A bundle with `/a/file` in it, as `glib-compile-resources` lays it out.
    pub(crate) fn bundle(file: &[u8], compressed: bool) -> Vec<u8> {
        let mut value = Vec::new();
        value.extend((file.len() as u32).to_le_bytes());
        value.extend(u32::from(compressed).to_le_bytes());
        if compressed {
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(file).unwrap();
            value.extend(encoder.finish().unwrap());
        } else {
            value.extend(file);
            value.push(0);
        }
        value.extend(b"\0(uuay)");
        let (table, table_end) = (24u32, 24 + 8 + 2 * ITEM as u32);
        let mut data = Vec::new();
        data.extend(b"GVariant");
        for number in [0, 0, table, table_end, 0, 0] {
            data.extend(u32::to_le_bytes(number));
        }
        let keys = table_end;
        let mut item = |parent: u32, key: u32, length: u16, kind: u8, start: u32, end: u32| {
            data.extend(0u32.to_le_bytes());
            data.extend(parent.to_le_bytes());
            data.extend(key.to_le_bytes());
            data.extend(length.to_le_bytes());
            data.extend([kind, 0]);
            data.extend(start.to_le_bytes());
            data.extend(end.to_le_bytes());
        };
        item(u32::MAX, keys, 3, b'L', 0, 0);
        item(
            0,
            keys + 3,
            4,
            b'v',
            keys + 7,
            keys + 7 + value.len() as u32,
        );
        data.extend(b"/a/file");
        data.extend(value);
        data
    }

    #[test]
    fn files_are_read_packed_or_not() {
        for compressed in [false, true] {
            let bundle = bundle(b"hello there, hello there", compressed);
            assert_eq!(
                read(&bundle, "/a/file").as_deref(),
                Some(b"hello there, hello there".as_slice())
            );
            assert_eq!(read(&bundle, "/a/other"), None);
            assert_eq!(read(&bundle, "file"), None);
        }
    }

    #[test]
    fn a_broken_bundle_is_no_bundle() {
        for compressed in [false, true] {
            let whole = bundle(b"hello there, hello there", compressed);
            for end in 0..whole.len() {
                read(&whole[..end], "/a/file");
            }
            for ix in 0..whole.len() {
                for byte in [0, 1, 0x7f, 0xff] {
                    let mut broken = whole.clone();
                    broken[ix] = byte;
                    read(&broken, "/a/file");
                }
            }
        }
    }
}
