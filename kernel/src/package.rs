//! TEFP v2 packages. The Loader indexes the reserved table by slot,
//! including holes. Opening reads only the header and table. As in the SDK,
//! checksum and fingerprint verification are separate, explicit operations.

use siphasher::sip::SipHasher24;
use std::borrow::Cow;
use std::ffi::{CString, c_void};
use std::fs::File;
use std::hash::Hasher;
use std::io;
use std::path::Path;

mod abi;
mod write;
pub(crate) use abi::symbol;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum Error {
    InvalidArgument = -1,
    Signature = -2,
    Corrupt = -3,
    Memory = -4,
    Io = -5,
    NotFound = -7,
    Invalid = -8,
    NoFingerprint = -9,
    Integrity = -10,
    NoSpace = -11,
}

impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Io
    }
}

// The packed records double as the byte sequences hashed by the old SDK.
// Decoding fields by value avoids unaligned loads and references.
type Header = [u8; 52];
type Entry = [u8; 34];

fn field<const N: usize>(record: &[u8], offset: usize) -> [u8; N] {
    let mut bytes = [0; N];
    bytes.copy_from_slice(&record[offset..offset + N]);
    bytes
}

const HEADER_KEY: (u64, u64) = (0x0318030920211212, 0x49204c6f76652059);
const ENTRY_KEY: (u64, u64) = (0x6f75000000000000, 0xe5b08fe9b9ac);

fn hash((k0, k1): (u64, u64), first: &[u8], second: &[u8]) -> u64 {
    let mut hasher = SipHasher24::new_with_keys(k0, k1);
    hasher.write(first);
    hasher.write(second);
    hasher.finish()
}

fn signature(header: &Header, table: &[Entry], fingerprint: u64) -> u64 {
    let id = fingerprint.to_le_bytes();
    let keys = (hash(HEADER_KEY, &id, &[]), hash(ENTRY_KEY, &id, &[]));
    hash(keys, &header[..44], table.as_flattened())
}

fn buffer<T: Copy>(size: usize, fill: T) -> Result<Vec<T>, Error> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| Error::Memory)?;
    bytes.resize(size, fill);
    Ok(bytes)
}

// File reads use absolute offsets, so simultaneous readers share no cursor.
#[cfg(unix)]
fn read_at(file: &File, offset: u64, out: &mut [u8]) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(out, offset)
}

#[cfg(windows)]
fn read_at(file: &File, mut offset: u64, mut out: &mut [u8]) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !out.is_empty() {
        match file.seek_read(out, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                offset += n as u64;
                out = &mut out[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

enum Source {
    File(File, CString),
    // Constructed only by the SDK adapter. Its caller lends immutable bytes
    // until tefpkg_close, just as for the original TEF_ACCESS_MEMDATA handle.
    Memory(*const u8, u32),
    Building(Vec<u8>),
    ReadWrite(write::Stream),
}

impl Source {
    fn read(&self, offset: u64, len: usize) -> Result<Cow<'_, [u8]>, Error> {
        match self {
            Self::File(file, _) => {
                let mut bytes = buffer(len, 0)?;
                read_at(file, offset, &mut bytes)?;
                Ok(Cow::Owned(bytes))
            }
            Self::Memory(ptr, size) => {
                // SAFETY: open_from_memory requires one live, initialized byte
                // allocation of this size through close. u8 has alignment 1.
                let bytes = unsafe { std::slice::from_raw_parts(*ptr, *size as usize) };
                let start = usize::try_from(offset).map_err(|_| Error::Corrupt)?;
                let data = bytes.get(start..).and_then(|tail| tail.get(..len));
                Ok(Cow::Borrowed(data.ok_or(Error::Corrupt)?))
            }
            Self::ReadWrite(file) => {
                let mut bytes = buffer(len, 0)?;
                file.read_at(offset, &mut bytes)?;
                Ok(Cow::Owned(bytes))
            }
            // In-memory writers keep only the data section, with no header.
            Self::Building(_) => Err(Error::InvalidArgument),
        }
    }
}

/// The first field exposes the exact tefpkg_t layout. Both vectors are fixed
/// after construction, keeping all SDK entry pointers valid through close.
#[repr(C)]
pub(crate) struct Package {
    handle: abi::Handle,
    source: Source,
    table: Vec<Entry>,
    slots: Vec<*const Entry>,
}

impl Package {
    pub(crate) fn open(path: &Path) -> Result<Box<Self>, Error> {
        let file = crate::open_file(path)?;
        let name = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| Error::Io)?;
        Self::parse(Source::File(file, name))
    }

    fn parse(source: Source) -> Result<Box<Self>, Error> {
        let header: Header = field(&source.read(0, size_of::<Header>())?, 0);
        if header[..4] != *b"TEFP" || u16::from_le_bytes(field(&header, 4)) != 0x0200 {
            return Err(Error::Signature);
        }
        let count = u16::from_le_bytes(field(&header, 6));
        let reserved = u16::from_le_bytes(field(&header, 8));
        let offset = u32::from_le_bytes(field(&header, 12));
        let data_size = u32::from_le_bytes(field(&header, 16));
        let table_end = size_of::<Header>() + size_of::<Entry>() * usize::from(reserved);
        let len = match &source {
            Source::File(file, _) => file.metadata()?.len(),
            Source::Memory(_, len) => u64::from(*len),
            _ => return Err(Error::InvalidArgument),
        };
        if reserved == 0
            || count > reserved
            || (offset as usize) < table_end
            || u64::from(offset) + u64::from(data_size) > len
        {
            return Err(Error::Corrupt);
        }
        let mut table = buffer(reserved.into(), [0; size_of::<Entry>()])?;
        let bytes = table.as_flattened_mut();
        let start = size_of::<Header>() as u64;
        match &source {
            Source::File(file, _) => read_at(file, start, bytes)?,
            _ => bytes.copy_from_slice(&source.read(start, bytes.len())?),
        }
        let mut slots = buffer(table.len(), std::ptr::null())?;
        for (slot, entry) in slots.iter_mut().zip(&table) {
            *slot = entry;
        }
        let handle = abi::Handle::new(header, slots.as_ptr(), &source);
        Ok(Box::new(Self {
            handle,
            source,
            table,
            slots,
        }))
    }

    /// Borrowed by the Loader. Only the owning Box may close this handle.
    pub(crate) fn as_handle(&self) -> *mut c_void {
        std::ptr::from_ref(self).cast_mut().cast()
    }

    fn entry(&self, index: u32) -> Result<&Entry, Error> {
        let slot = index as usize;
        self.table
            .get(slot)
            .filter(|_| !self.slots[slot].is_null())
            .ok_or(Error::NotFound)
    }

    fn payload(&self, entry: &Entry) -> Result<Cow<'_, [u8]>, Error> {
        let base = u32::from_le_bytes(field(&self.handle.header, 12));
        let size = match &self.source {
            Source::ReadWrite(file) => file.used,
            _ => u32::from_le_bytes(field(&self.handle.header, 16)),
        };
        let offset = u32::from_le_bytes(field(entry, 4));
        let len = u32::from_le_bytes(field(entry, 8));
        if offset > size || len > size - offset {
            return Err(Error::Corrupt);
        }
        if let Source::Building(data) = &self.source {
            let bytes = data
                .get(offset as usize..(offset + len) as usize)
                .ok_or(Error::Corrupt)?;
            return Ok(Cow::Borrowed(bytes));
        }
        self.source
            .read(u64::from(base) + u64::from(offset), len as usize)
    }

    pub(crate) fn extract(&self, index: u32) -> Result<Vec<u8>, Error> {
        let block = self.block(index)?;
        if block.codec == 0
            && let Cow::Owned(data) = block.bytes
        {
            return Ok(data);
        }
        let mut out = buffer(block.size, 0)?;
        block.decode(&mut out)?;
        Ok(out)
    }

    fn block(&self, index: u32) -> Result<Block<'_>, Error> {
        let entry = self.entry(index)?;
        let size = output_size(entry)?;
        let bytes = self.payload(entry)?;
        Ok(Block {
            size,
            bytes,
            codec: entry[32],
        })
    }

    fn verify_entry(&self, index: u32) -> Result<(), Error> {
        let mut entry = *self.entry(index)?;
        let data = self.payload(&entry)?;
        let checksum = u64::from_le_bytes(field(&entry, 16));
        entry[4..8].fill(0);
        entry[16..24].fill(0);
        if hash(ENTRY_KEY, &data, &entry) != checksum {
            return Err(Error::Signature);
        }
        Ok(())
    }

    fn header_valid(&self) -> bool {
        let header = &self.handle.header;
        hash(HEADER_KEY, &header[..28], &[]) == u64::from_le_bytes(field(header, 28))
    }

    fn verify_pkg(&self) -> Result<(), Error> {
        let header = &self.handle.header;
        if !self.header_valid()
            || hash(ENTRY_KEY, &header[..36], self.table.as_flattened())
                != u64::from_le_bytes(field(header, 36))
        {
            return Err(Error::Integrity);
        }
        Ok(())
    }

    fn verify_signature(&self, fingerprint: u64) -> Result<(), Error> {
        if fingerprint == 0 {
            return Err(Error::NoFingerprint);
        }
        let header = &self.handle.header;
        if !self.header_valid()
            || signature(header, &self.table, fingerprint) != u64::from_le_bytes(field(header, 44))
        {
            return Err(Error::Signature);
        }
        Ok(())
    }
}

struct Block<'a> {
    size: usize,
    bytes: Cow<'a, [u8]>,
    codec: u8,
}

impl Block<'_> {
    fn decode(&self, out: &mut [u8]) -> Result<(), Error> {
        if self.codec == 0 {
            out.copy_from_slice(&self.bytes);
        } else {
            // Both the normal and HC encoders produce a raw LZ4 block.
            let n =
                lz4_flex::block::decompress_into(&self.bytes, out).map_err(|_| Error::Corrupt)?;
            if n != out.len() {
                return Err(Error::Corrupt);
            }
        }
        Ok(())
    }
}

fn output_size(entry: &Entry) -> Result<usize, Error> {
    let packed = u32::from_le_bytes(field(entry, 8));
    let size = u32::from_le_bytes(field(entry, 12));
    if packed == 0 || size == 0 || size > i32::MAX as u32 {
        return Err(Error::Corrupt);
    }
    match entry[32] {
        0 if size == packed => Ok(size as usize),
        // LZ4's length extension consumes at least one byte per 255 bytes.
        1 | 2 if size <= packed.saturating_mul(255) => Ok(size as usize),
        _ => Err(Error::Corrupt),
    }
}
