//! TEFSAVE v0/v1 sidecar container. Callers own the payload format of their
//! segments. The container preserves unrecognized payloads, flags and IDs.
//! Writes create a verified sibling copy. They never replace a live save.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

const HEADER_BYTES: usize = 32;
const ENTRY_BYTES: usize = 16;
const MAX_SEGMENTS: usize = 16;
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Default)]
struct Entry {
    id: u32,
    flags: u32,
    offset: u32,
    length: u32,
}

struct Index {
    kind: u32,
    segments: [Entry; MAX_SEGMENTS],
    count: usize,
    skipped: u32,
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < table.len() {
        let mut crc = i as u32;
        let mut bits = 8;
        while bits > 0 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            bits -= 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc = (crc >> 8) ^ CRC_TABLE[(crc as u8 ^ byte) as usize];
    }
    !crc
}

fn word(input: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*input.get(offset..)?.first_chunk()?))
}

fn parse(bytes: &[u8]) -> Option<Index> {
    let header = bytes.first_chunk::<HEADER_BYTES>()?;
    if bytes.len() > MAX_BYTES || &header[..7] != b"TEFSAVE" || word(header, 8)? > 1 {
        return None;
    }
    let count = word(header, 24)? as usize;
    if count > MAX_SEGMENTS || word(header, 28)? != crc32(&header[..28]) {
        return None;
    }
    let entries = bytes.get(HEADER_BYTES..HEADER_BYTES + count * ENTRY_BYTES)?;
    let mut index = Index {
        kind: word(header, 12)?,
        segments: [Entry::default(); MAX_SEGMENTS],
        count,
        skipped: 0,
    };
    for (i, entry) in entries.as_chunks::<ENTRY_BYTES>().0.iter().enumerate() {
        let mut segment = Entry {
            id: word(entry, 0)?,
            flags: word(entry, 4)?,
            offset: word(entry, 8)?,
            length: word(entry, 12)?,
        };
        let payload = bytes
            .get(segment.offset as usize..)?
            .get(..segment.length as usize)?;
        if segment.flags & 1 != 0 && payload.len() >= 4 {
            let (data, checksum) = payload.split_at(payload.len() - 4);
            if crc32(data) != word(checksum, 0)? {
                index.skipped |= 1 << i;
                segment.length = 0;
            }
        }
        *index.segments.get_mut(i)? = segment;
    }
    Some(index)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// A checked, immutable snapshot. An invalid header or out-of-bounds segment
/// prevents opening the file. One failed segment CRC leaves its neighbors usable.
pub struct Save {
    bytes: Vec<u8>,
    index: Index,
}

#[derive(Clone, Copy, Debug)]
pub struct Segment<'a> {
    pub id: u32,
    pub flags: u32,
    /// Bytes excluding the optional CRC. None indicates a failed checksum.
    pub payload: Option<&'a [u8]>,
}

impl Save {
    /// Create an empty v1 sidecar. The legacy kinds are player (1), world (2)
    /// and key bindings (3).
    pub fn new(kind: u32) -> Self {
        let mut bytes = vec![0; HEADER_BYTES];
        bytes[..7].copy_from_slice(b"TEFSAVE");
        bytes[8] = 1;
        bytes[12..16].copy_from_slice(&kind.to_le_bytes());
        bytes[16] = 1;
        seal(&mut bytes);
        Self {
            bytes,
            index: Index {
                kind,
                segments: [Entry::default(); MAX_SEGMENTS],
                count: 0,
                skipped: 0,
            },
        }
    }

    pub fn from_bytes(bytes: Vec<u8>) -> io::Result<Self> {
        let index = parse(&bytes).ok_or_else(|| invalid("invalid TEFSAVE header or index"))?;
        Ok(Self { bytes, index })
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        if size > MAX_BYTES as u64 {
            return Err(invalid("TEFSAVE exceeds 64 MiB"));
        }
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        Self::from_bytes(bytes)
    }

    pub fn kind(&self) -> u32 {
        self.index.kind
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn segments(&self) -> impl ExactSizeIterator<Item = Segment<'_>> {
        self.entries().iter().enumerate().map(|(i, entry)| {
            let start = entry.offset as usize;
            let bytes = &self.bytes[start..start + entry.length as usize];
            let payload = if self.index.skipped & (1 << i) != 0 {
                None
            } else if entry.flags & 1 != 0 && bytes.len() >= 4 {
                Some(&bytes[..bytes.len() - 4])
            } else {
                Some(bytes)
            };
            Segment {
                id: entry.id,
                flags: entry.flags,
                payload,
            }
        })
    }

    fn entries(&self) -> &[Entry] {
        &self.index.segments[..self.index.count]
    }

    // Legacy readers tolerate padding, aliases, short CRCs, and duplicate IDs.
    // Do not silently discard bytes or guess which entry to update.
    fn check_writable(&self) -> io::Result<()> {
        if self.index.skipped != 0 {
            return Err(invalid("TEFSAVE contains a failed segment checksum"));
        }
        let mut next = HEADER_BYTES + self.index.count * ENTRY_BYTES;
        for (i, entry) in self.entries().iter().enumerate() {
            if entry.offset as usize != next
                || (entry.flags & 1 != 0 && entry.length < 4)
                || self.entries()[..i].iter().any(|e| e.id == entry.id)
            {
                return Err(invalid("ambiguous TEFSAVE layout"));
            }
            next += entry.length as usize;
        }
        if next != self.bytes.len() {
            return Err(invalid("unindexed TEFSAVE bytes"));
        }
        Ok(())
    }

    /// Replace named payloads in place in the table order and append new IDs.
    /// Unspecified segments, including those belonging to disabled Mods, stay.
    /// Updates contain payload bytes only. This writer appends the CRC itself.
    pub fn with_updates(&self, updates: &[(u32, &[u8])]) -> io::Result<Self> {
        self.check_writable()?;
        let mut segments: Vec<_> = self.segments().collect();
        for (i, &(id, bytes)) in updates.iter().enumerate() {
            if updates[..i].iter().any(|&(other, _)| other == id) {
                return Err(invalid("duplicate TEFSAVE update"));
            }
            if let Some(seg) = segments.iter_mut().find(|s| s.id == id) {
                if seg.flags & !1 != 0 {
                    return Err(invalid("unsupported flags on updated TEFSAVE segment"));
                }
                seg.payload = Some(bytes);
            } else {
                if segments.len() == MAX_SEGMENTS {
                    return Err(invalid("too many TEFSAVE segments"));
                }
                segments.push(Segment {
                    id,
                    flags: 1,
                    payload: Some(bytes),
                });
            }
        }

        let table_end = HEADER_BYTES + ENTRY_BYTES * segments.len();
        let mut total = table_end;
        for seg in &segments {
            let len = seg
                .payload
                .ok_or_else(|| invalid("missing TEFSAVE payload"))?
                .len();
            total = total
                .checked_add(len + 4 * (seg.flags as usize & 1))
                .filter(|n| *n <= MAX_BYTES)
                .ok_or_else(|| invalid("TEFSAVE exceeds 64 MiB"))?;
        }
        let mut bytes = Vec::with_capacity(total);
        bytes.extend_from_slice(&self.bytes[..24]);
        bytes.extend_from_slice(&(segments.len() as u32).to_le_bytes());
        bytes.resize(table_end, 0);
        seal(&mut bytes);
        for (i, segment) in segments.iter().enumerate() {
            let data = segment
                .payload
                .ok_or_else(|| invalid("missing TEFSAVE payload"))?;
            let offset = bytes.len();
            bytes.extend_from_slice(data);
            if segment.flags & 1 != 0 {
                bytes.extend_from_slice(&crc32(data).to_le_bytes());
            }
            let length = bytes.len() - offset;
            let start = HEADER_BYTES + i * ENTRY_BYTES;
            for (j, word) in [segment.id, segment.flags, offset as u32, length as u32]
                .iter()
                .enumerate()
            {
                let pos = start + 4 * j;
                bytes[pos..pos + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        Self::from_bytes(bytes)
    }

    /// Publish a new file without overwriting the destination or a stale
    /// staging file. Android uses renameat2 because app storage may forbid
    /// hard links. Both operations fail closed on unsupported filesystems.
    pub fn write_new(&self, path: &Path) -> io::Result<()> {
        self.check_writable()?;
        let mut name = path.as_os_str().to_owned();
        name.push(".tmp");
        let tmp = Path::new(&name);
        let mut file = File::create_new(tmp)?;
        let result = (|| {
            file.write_all(&self.bytes)?;
            file.sync_all()?;
            drop(file);
            let actual = Self::open(tmp)?;
            if actual.bytes != self.bytes {
                return Err(invalid("TEFSAVE verification mismatch"));
            }
            // A concurrent creator wins without either file being replaced.
            publish(tmp, path)
        })();
        if result.is_err() || !cfg!(target_os = "android") {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

#[cfg(not(target_os = "android"))]
fn publish(tmp: &Path, path: &Path) -> io::Result<()> {
    fs::hard_link(tmp, path)
}

#[cfg(target_os = "android")]
fn publish(tmp: &Path, path: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let tmp = std::ffi::CString::new(tmp.as_os_str().as_bytes())?;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: Both NUL-terminated sibling paths are live for this syscall.
    // The no-replace flag prevents a concurrent save from being overwritten.
    let status = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            tmp.as_ptr(),
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn seal(bytes: &mut [u8]) {
    let crc = crc32(&bytes[..28]);
    bytes[28..32].copy_from_slice(&crc.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> [u8; 57] {
        let mut data = [0; 57];
        data[..7].copy_from_slice(b"TEFSAVE");
        data[7] = 0xfa;
        data[8] = 1;
        data[12] = 2;
        data[24] = 1;
        data[32] = 0xfd;
        data[36] = 1;
        data[40] = 48;
        data[44] = 9;
        data[48..53].copy_from_slice(b"hello");
        data[53..].copy_from_slice(&0x3610_a686u32.to_le_bytes());
        seal(&mut data);
        data
    }

    #[test]
    fn accepts_the_old_padding_byte_and_preserves_unknown_segments() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let index = parse(&sample()).unwrap();
        assert_eq!((index.kind, index.count, index.skipped), (2, 1, 0));
        assert_eq!(index.segments[0].id, 0xfd);
        assert_eq!(index.segments[0].length, 9);
    }

    #[test]
    fn rejects_every_truncation_and_out_of_bounds_entry() {
        let mut bytes = sample();
        for length in 0..bytes.len() {
            assert!(parse(&bytes[..length]).is_none());
        }
        bytes[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&bytes).is_none());
        bytes[40..44].copy_from_slice(&48u32.to_le_bytes());
        bytes[44..48].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&bytes).is_none());
    }

    #[test]
    fn distinguishes_bad_payload_from_bad_header() {
        let mut data = sample();
        data[48] ^= 1;
        let index = parse(&data).unwrap();
        assert_eq!((index.skipped, index.segments[0].length), (1, 0));
        data[36] = 0;
        assert_eq!(parse(&data).unwrap().segments[0].length, 9);
        data[28] ^= 1;
        assert!(parse(&data).is_none());
    }

    #[test]
    fn honors_legacy_version_and_segment_limits() {
        let mut data = sample();
        data[8] = 2;
        seal(&mut data);
        assert!(parse(&data).is_none());
        data[8] = 0;
        data[24] = 0;
        seal(&mut data);
        assert_eq!(parse(&data).unwrap().count, 0);
        data[24] = 17;
        seal(&mut data);
        assert!(parse(&data).is_none());
    }

    #[test]
    fn matches_old_writer_and_preserves_unrecognized_segments() {
        // tef_save_file_write from TEF-Project 923fe11b, kind=world.
        let old = b"TEFSAVE\0\x01\0\0\0\x02\0\0\0\x01\0\0\0\0\0\0\0\x02\0\0\0\x18\x42\x1d\x6c\
                    \x01\0\0\0\x01\0\0\0\x40\0\0\0\x09\0\0\0\
                    \xfd\0\0\0\x01\0\0\0\x49\0\0\0\x13\0\0\0\
                    hello\x86\xa6\x10\x36unknown\0payload\xc0\x74\x4f\x11";
        let fresh = Save::new(2)
            .with_updates(&[(1, b"hello"), (0xfd, b"unknown\0payload")])
            .unwrap();
        assert_eq!(fresh.as_bytes(), old);
        let input = Save::from_bytes(old.to_vec()).unwrap();
        let updated = input
            .with_updates(&[(1, b"hello Rust"), (7, b"tile")])
            .unwrap();
        let segments: Vec<_> = updated.segments().collect();
        assert_eq!(segments[0].payload, Some(b"hello Rust".as_slice()));
        assert_eq!(segments[1].id, 0xfd);
        assert_eq!(segments[1].payload, Some(b"unknown\0payload".as_slice()));
        assert_eq!(segments[2].payload, Some(b"tile".as_slice()));
        assert_eq!(input.as_bytes(), old);
        let padded = Save::from_bytes(sample().to_vec()).unwrap();
        assert_eq!(padded.with_updates(&[]).unwrap().as_bytes(), sample());
    }

    #[test]
    fn damaged_or_ambiguous_layouts_are_read_only() {
        let mut bytes = sample().to_vec();
        bytes[48] ^= 1;
        let damaged = Save::from_bytes(bytes).unwrap();
        assert_eq!(damaged.segments().next().unwrap().payload, None);
        assert!(damaged.with_updates(&[(1, b"new")]).is_err());
        let mut trailing = sample().to_vec();
        trailing.push(42);
        assert!(
            Save::from_bytes(trailing)
                .unwrap()
                .with_updates(&[])
                .is_err()
        );
        let mut unknown_flags = sample();
        unknown_flags[36] |= 4;
        let opaque = Save::from_bytes(unknown_flags.to_vec()).unwrap();
        assert!(opaque.with_updates(&[(0xfd, b"lost")]).is_err());
        assert_eq!(opaque.with_updates(&[]).unwrap().as_bytes(), unknown_flags);
    }

    #[test]
    fn staging_never_overwrites_an_earlier_snapshot() {
        let dir = std::env::temp_dir().join(format!("rusttef-save-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dest = dir.join("copy.tef");
        let tmp = dir.join("copy.tef.tmp");
        let old = Save::from_bytes(sample().to_vec()).unwrap();
        fs::write(&tmp, b"incomplete").unwrap();
        assert_eq!(
            old.write_new(&dest).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&tmp).unwrap(), b"incomplete");
        assert!(!dest.exists());
        fs::remove_file(&tmp).unwrap();
        old.write_new(&dest).unwrap();
        let other = old.with_updates(&[(7, b"tile")]).unwrap();
        assert_eq!(
            other.write_new(&dest).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(Save::open(&dest).unwrap().as_bytes(), old.as_bytes());
        assert!(!tmp.exists());
        fs::remove_file(dest).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
