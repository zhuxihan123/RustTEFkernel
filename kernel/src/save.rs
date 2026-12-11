use std::ffi::c_int;

const HEADER_BYTES: usize = 32;
const ENTRY_BYTES: usize = 16;
const MAX_SEGMENTS: usize = 16;
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Segment {
    id: u32,
    flags: u32,
    offset: u32,
    length: u32,
}

struct Index {
    kind: u32,
    segments: [Segment; MAX_SEGMENTS],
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
        segments: [Segment::default(); MAX_SEGMENTS],
        count,
        skipped: 0,
    };
    for (i, entry) in entries.as_chunks::<ENTRY_BYTES>().0.iter().enumerate() {
        let mut segment = Segment {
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

/// # Safety
/// The synchronous reader lends `len` initialized bytes, two aligned u32
/// outputs and space for 16 aligned C segment entries. All regions are disjoint.
/// The C reader retains its buffer, including the extra sentinel byte.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rusttef_parse_save(
    data: *const u8,
    len: usize,
    kind: *mut u32,
    segments: *mut Segment,
    skipped: *mut u32,
) -> c_int {
    if data.is_null()
        || kind.is_null()
        || segments.is_null()
        || skipped.is_null()
        || len > MAX_BYTES
    {
        return -1;
    }
    // SAFETY: The C reader owns this bounded immutable buffer until return.
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    let Some(index) = parse(bytes) else {
        return -1;
    };
    // SAFETY: The checked table contains at most 16 entries. Publish the fields
    // only once the entire table is valid, without retaining any file pointers.
    unsafe {
        kind.write(index.kind);
        skipped.write(index.skipped);
        segments.copy_from_nonoverlapping(index.segments.as_ptr(), index.count);
    }
    index.count as c_int
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seal(bytes: &mut [u8]) {
        let crc = crc32(&bytes[..28]);
        bytes[28..32].copy_from_slice(&crc.to_le_bytes());
    }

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
}
