//! The SDK creates writable packages with an immutable number of slots.
//! Publish a new slot only after successfully appending its whole payload.

use super::{
    ENTRY_KEY, Entry, Error, HEADER_KEY, Header, Package, Source, abi, buffer, field, hash,
    signature,
};
use std::borrow::Cow;
use std::ffi::CStr;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::time::{SystemTime, UNIX_EPOCH};

fn timestamp() -> [u8; 8] {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_le_bytes()
}

fn compress(data: &[u8], codec: u8) -> Result<Cow<'_, [u8]>, Error> {
    if codec == 0 {
        return Ok(Cow::Borrowed(data));
    }
    // The two SDK tags share a raw LZ4 block decoder. Preserve the requested
    // tag and level in the metadata. This encoder has no HC search level.
    let mut out = buffer(lz4_flex::block::get_maximum_output_size(data.len()), 0)?;
    let n = lz4_flex::block::compress_into(data, &mut out).map_err(|_| Error::InvalidArgument)?;
    out.truncate(n);
    Ok(Cow::Owned(out))
}

impl Package {
    pub(super) fn create(reserved: u16, name: Option<&CStr>) -> Result<Box<Self>, Error> {
        if reserved == 0 {
            return Err(Error::Invalid);
        }
        let mut header: Header = [0; size_of::<Header>()];
        let table = buffer(usize::from(reserved), [0; size_of::<Entry>()])?;
        let mut slots = buffer(table.len(), ptr::null())?;
        let offset = (header.len() + table.as_flattened().len()) as u32;
        header[..6].copy_from_slice(b"TEFP\0\x02");
        header[8..10].copy_from_slice(&reserved.to_le_bytes());
        header[12..16].copy_from_slice(&offset.to_le_bytes());
        header[20..28].copy_from_slice(&timestamp());
        let source = if let Some(name) = name {
            let mut file = Stream::create(name)?;
            file.write_at(0, &header)?;
            file.write_at(header.len() as u64, table.as_flattened())?;
            Source::ReadWrite(file)
        } else {
            Source::Building(Vec::new())
        };
        let handle = abi::Handle::new(header, slots.as_mut_ptr(), &source);
        Ok(Box::new(Self {
            handle,
            source,
            table,
            slots,
        }))
    }

    pub(super) fn add_file(&mut self, path: &Path, codec: i32, level: u8) -> Result<(), Error> {
        let file = crate::open_file(path)?;
        let size = file.metadata()?.len();
        if size == 0 || size > i32::MAX as u64 {
            return Err(Error::InvalidArgument);
        }
        let mut bytes = buffer(size as usize, 0)?;
        super::read_at(&file, 0, &mut bytes)?;
        self.add(&bytes, codec, level)
    }

    pub(super) fn add(&mut self, data: &[u8], codec: i32, level: u8) -> Result<(), Error> {
        if data.is_empty() || !(0..=2).contains(&codec) || data.len() > i32::MAX as usize {
            return Err(Error::InvalidArgument);
        }
        let header = &mut self.handle.header;
        let count = u16::from_le_bytes(field(header, 6));
        let slot = usize::from(count);
        if slot >= self.table.len() {
            return Err(Error::NoSpace);
        }
        let offset = match &self.source {
            Source::Building(bytes) => bytes.len() as u32,
            Source::ReadWrite(file) => file.used,
            _ => return Err(Error::InvalidArgument),
        };
        let data_offset = u32::from_le_bytes(field(header, 12));
        let bytes = compress(data, codec as u8)?;
        let len = u32::try_from(bytes.len()).map_err(|_| Error::Memory)?;
        let end = offset
            .checked_add(len)
            .filter(|n| *n <= u32::MAX - data_offset)
            .ok_or(Error::Memory)?;
        let mut entry: Entry = [0; size_of::<Entry>()];
        entry[..4].copy_from_slice(&u32::from(count).to_le_bytes());
        entry[8..12].copy_from_slice(&len.to_le_bytes());
        entry[12..16].copy_from_slice(&(data.len() as u32).to_le_bytes());
        entry[24..32].copy_from_slice(&timestamp());
        entry[32] = codec as u8;
        entry[33] = level;
        let checksum = hash(ENTRY_KEY, &bytes, &entry);
        entry[4..8].copy_from_slice(&offset.to_le_bytes());
        entry[16..24].copy_from_slice(&checksum.to_le_bytes());

        match &mut self.source {
            Source::Building(payload) => {
                payload
                    .try_reserve(bytes.len())
                    .map_err(|_| Error::Memory)?;
                payload.extend_from_slice(&bytes);
                self.handle.source = payload.as_ptr();
                header[16..20].copy_from_slice(&end.to_le_bytes());
            }
            Source::ReadWrite(file) => {
                file.write_at(u64::from(data_offset + offset), &bytes)?;
                file.used = end;
            }
            _ => return Err(Error::InvalidArgument),
        }
        self.table[slot] = entry;
        self.slots[slot] = &self.table[slot];
        header[6..8].copy_from_slice(&(count + 1).to_le_bytes());
        header[20..28].copy_from_slice(&entry[24..32]);
        Ok(())
    }

    pub(super) fn sign(&mut self, fingerprint: u64) {
        let header = &mut self.handle.header;
        let checksum = hash(HEADER_KEY, &header[..28], &[]);
        header[28..36].copy_from_slice(&checksum.to_le_bytes());
        let content = hash(ENTRY_KEY, &header[..36], self.table.as_flattened());
        header[36..44].copy_from_slice(&content.to_le_bytes());
        if fingerprint != 0 {
            let value = signature(header, &self.table, fingerprint);
            header[44..52].copy_from_slice(&value.to_le_bytes());
        }
    }

    pub(super) fn save(&mut self, fingerprint: u64) -> Result<(), Error> {
        match &self.source {
            Source::Building(_) => (),
            Source::ReadWrite(file) => {
                self.handle.header[16..20].copy_from_slice(&file.used.to_le_bytes())
            }
            _ => return Err(Error::InvalidArgument),
        }
        self.sign(fingerprint);
        if let Source::ReadWrite(file) = &mut self.source {
            file.write_at(0, &self.handle.header)?;
            file.write_at(size_of::<Header>() as u64, self.table.as_flattened())?;
            file.flush()?;
        }
        Ok(())
    }

    pub(super) fn save_memory(&mut self, path: &Path, fingerprint: u64) -> Result<(), Error> {
        let Source::Building(_) = &self.source else {
            return Err(Error::InvalidArgument);
        };
        self.sign(fingerprint);
        let mut file = File::create(path)?;
        file.write_all(&self.handle.header)?;
        file.write_all(self.table.as_flattened())?;
        if let Source::Building(data) = &self.source {
            file.write_all(data)?;
        }
        file.flush()?;
        Ok(())
    }
}

/// Writable file handles expose a real FILE* in the legacy union. Keep stdio
/// confined here. Like the SDK, callers serialize operations on these handles.
pub(super) struct Stream {
    file: NonNull<libc::FILE>,
    pub(super) used: u32,
}

impl Stream {
    fn create(name: &CStr) -> Result<Self, Error> {
        // SAFETY: both C strings are valid during fopen. Stream takes sole
        // ownership of the returned FILE, closed exactly once in Drop.
        let raw = unsafe { libc::fopen(name.as_ptr(), c"wb+".as_ptr()) };
        Ok(Self {
            file: NonNull::new(raw).ok_or(Error::Io)?,
            used: 0,
        })
    }

    pub(super) fn as_ptr(&self) -> *const u8 {
        self.file.as_ptr().cast()
    }

    fn seek(&self, offset: u64) -> Result<(), Error> {
        let offset = libc::c_long::try_from(offset).map_err(|_| Error::Io)?;
        // SAFETY: Stream owns a live FILE. Only absolute positions are used.
        if unsafe { libc::fseek(self.file.as_ptr(), offset, libc::SEEK_SET) } != 0 {
            return Err(Error::Io);
        }
        Ok(())
    }

    pub(super) fn read_at(&self, offset: u64, out: &mut [u8]) -> Result<(), Error> {
        self.seek(offset)?;
        // SAFETY: out is exclusively writable for its full length during fread.
        let n = unsafe { libc::fread(out.as_mut_ptr().cast(), 1, out.len(), self.file.as_ptr()) };
        if n != out.len() {
            return Err(Error::Io);
        }
        Ok(())
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), Error> {
        self.seek(offset)?;
        // SAFETY: data is initialized, immutable and live throughout fwrite.
        let n = unsafe { libc::fwrite(data.as_ptr().cast(), 1, data.len(), self.file.as_ptr()) };
        if n != data.len() {
            return Err(Error::Io);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Error> {
        // SAFETY: this Stream owns a valid, open output FILE.
        if unsafe { libc::fflush(self.file.as_ptr()) } != 0 {
            return Err(Error::Io);
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: SDK users only borrow the pointer. Stream exclusively owns it.
        unsafe { libc::fclose(self.file.as_ptr()) };
    }
}
