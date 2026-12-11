// The old kernel consumes up to 255 bytes per fgets call, including any LF.
pub(crate) const RECORD_CAPACITY: usize = 256;

// A true result leaves a nonempty C string at the start of the buffer.
pub(crate) fn terminate_mod_id(record: &mut [u8; RECORD_CAPACITY]) -> bool {
    if matches!(record[0], 0 | b'\r' | b'\n' | b'#' | b';') {
        return false;
    }

    let Some(terminator) = record
        .iter_mut()
        .find(|byte| matches!(**byte, 0 | b'\r' | b'\n'))
    else {
        return false;
    };
    *terminator = 0;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    fn assert_id(input: &[u8], expected: Option<&[u8]>) {
        let mut record = [0; RECORD_CAPACITY];
        record[..input.len()].copy_from_slice(input);
        let id = terminate_mod_id(&mut record)
            .then(|| CStr::from_bytes_until_nul(&record).unwrap().to_bytes());
        assert_eq!(id, expected);
    }

    #[test]
    fn accepts_existing_mod_ids_and_strips_line_endings() {
        assert_id(b"efmod.test.town_npc\r\n", Some(b"efmod.test.town_npc"));
        assert_id(b"lzup.lua.creativemenu", Some(b"lzup.lua.creativemenu"));
        assert_id(b"example\rignored\n", Some(b"example"));
    }

    #[test]
    fn matches_legacy_comment_and_whitespace_rules() {
        for input in [b"".as_slice(), b"\n", b"\r\n", b"#comment", b";comment"] {
            assert_id(input, None);
        }
        assert_id(b" #literal \n", Some(b" #literal "));
        assert_id(b"demo;keep", Some(b"demo;keep"));
    }

    #[test]
    fn reads_ids_as_bytes_and_stops_at_the_first_nul() {
        let unicode = "旧模组".as_bytes();
        assert_id(unicode, Some(unicode));
        assert_id(b"legacy\xff\0ignored", Some(b"legacy\xff"));
    }

    #[test]
    fn accepts_the_largest_legacy_record() {
        let record = [b'x'; RECORD_CAPACITY - 1];
        assert_id(&record, Some(&record));
        assert_id(&[b'x'; RECORD_CAPACITY], None);
    }
}
