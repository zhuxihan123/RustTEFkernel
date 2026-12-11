use super::*;
use std::mem::offset_of;

fn sample(codec: u8, packed: &[u8], size: u32) -> Vec<u8> {
    // Slot zero is reserved but empty. The only live entry is at slot one.
    let mut bytes = vec![0u8; 120];
    bytes[..6].copy_from_slice(b"TEFP\0\x02");
    bytes[6] = 1;
    bytes[8] = 2;
    bytes[12] = 120;
    bytes[16..20].copy_from_slice(&(packed.len() as u32).to_le_bytes());
    bytes[86] = 1;
    bytes[94..98].copy_from_slice(&(packed.len() as u32).to_le_bytes());
    bytes[98..102].copy_from_slice(&size.to_le_bytes());
    bytes[118] = codec;
    bytes.extend_from_slice(packed);
    bytes
}

fn extract(bytes: &[u8], slot: u32) -> Result<Vec<u8>, Error> {
    // Keep the bytes live and immutable until the package drops.
    let pkg = Package::parse(Source::Memory(bytes.as_ptr(), bytes.len() as u32))?;
    pkg.extract(slot)
}

#[test]
fn rejects_truncation_and_overflow_before_allocating() {
    let mut bytes = sample(0, b"hello", 5);
    for n in 0..bytes.len() {
        assert!(extract(&bytes[..n], 1).is_err());
    }
    for offset in [12, 16, 90, 94, 98] {
        let mut invalid = bytes.clone();
        invalid[offset..offset + 4].fill(0xff);
        assert_eq!(extract(&invalid, 1), Err(Error::Corrupt));
    }
    bytes[12] = 119;
    assert_eq!(extract(&bytes, 1), Err(Error::Corrupt));
    bytes[0] = 0;
    assert_eq!(extract(&bytes, 1), Err(Error::Signature));
}

#[test]
fn distinguishes_raw_lz4_hc_and_invalid_blocks() {
    assert_eq!(extract(&sample(0, b"hello", 5), 1).unwrap(), b"hello");
    for codec in [1, 2] {
        assert_eq!(
            extract(&sample(codec, b"\x50hello", 5), 1).unwrap(),
            b"hello"
        );
        assert_eq!(
            extract(&sample(codec, b"\x50hello", 6), 1),
            Err(Error::Corrupt)
        );
        assert_eq!(
            extract(&sample(codec, &[0xff], u32::MAX), 1),
            Err(Error::Corrupt)
        );
    }
    assert_eq!(extract(&sample(3, b"hello", 5), 1), Err(Error::Corrupt));
    assert_eq!(extract(&sample(0, b"hello", 4), 1), Err(Error::Corrupt));
}

#[test]
fn legacy_memory_handle_reserves_slots_and_transfers_c_buffer() {
    assert_eq!(offset_of!(Package, handle), 0);
    if size_of::<usize>() == 8 {
        assert_eq!(size_of::<Handle>(), 80);
        assert_eq!(offset_of!(Handle, entries), 56);
        assert_eq!(offset_of!(Handle, source), 64);
        assert_eq!(offset_of!(Handle, mode), 72);
        assert_eq!(offset_of!(Handle, memory_size), 76);
    }
    let bytes = sample(2, b"\x50hello", 5);
    let mut pkg = ptr::null_mut();
    let mut info = ptr::null();
    let mut data = ptr::null_mut();
    let mut len = 0;
    // SAFETY: bytes outlive the handle. All pointer slots are separate,
    // initialized locals and only the successful result is freed by libc.
    unsafe {
        assert_eq!(
            tefpkg_open_from_memory(bytes.as_ptr(), bytes.len() as u32, &mut pkg),
            0
        );
        let p = pkg.as_ref().unwrap();
        assert_eq!(p.as_handle(), pkg.cast());
        assert_eq!(p.handle.source, bytes.as_ptr());
        assert_eq!(tefpkg_get_entries_count(Some(p)), 1);
        assert_eq!(tefpkg_get_reserved_entries(Some(p)), 2);
        assert_eq!(tefpkg_get_entry_info(Some(p), 0, &mut info), 0);
        assert_eq!(tefpkg_get_entry_info(Some(p), 1, &mut info), 0);
        assert_eq!(info, *p.handle.entries.add(1));
        assert_eq!(tefpkg_get_entry_info(Some(p), 2, &mut info), -7);
        assert_eq!(tefpkg_verify_signature(Some(p), 0), -9);
        assert_eq!(tefpkg_verify_signature(Some(p), 1), -2);
        assert_eq!(tefpkg_verify_pkg(Some(p)), -10);
        assert_eq!(tefpkg_verify_entry(Some(p), 1), -2);
        assert_eq!(
            tefpkg_extract_entry_to_memory(Some(p), 1, &mut data, &mut len),
            0
        );
        assert_eq!(std::slice::from_raw_parts(data, len as usize), b"hello");
        libc::free(data.cast());
        assert_eq!(
            tefpkg_extract_entry_to_memory(Some(p), 0, &mut data, &mut len),
            -3
        );
        assert!(data.is_null());
        assert_eq!(len, 0);
        tefpkg_close(pkg);
    }
}

#[test]
fn writer_publishes_successful_slots_only_and_signs_the_reserved_table() {
    let mut pkg = Package::create(3, None).unwrap();
    assert_eq!(pkg.add(b"", 0, 0), Err(Error::InvalidArgument));
    assert_eq!(pkg.add(b"bad", 3, 0), Err(Error::InvalidArgument));
    assert_eq!(pkg.entry(0), Err(Error::NotFound));
    let input = b"repeated text ".repeat(120);
    for codec in 0..3 {
        pkg.add(&input, codec, 9).unwrap();
        let index = codec as u32;
        assert_eq!(pkg.extract(index).unwrap(), input);
        pkg.verify_entry(index).unwrap();
        pkg.save(42).unwrap();
        pkg.verify_pkg().unwrap();
        pkg.verify_signature(42).unwrap();
        assert_eq!(pkg.verify_signature(43), Err(Error::Signature));
    }
    assert_eq!(pkg.add(b"extra", 0, 0), Err(Error::NoSpace));
    pkg.verify_signature(42).unwrap();
}

#[test]
fn writer_round_trip_through_both_storage_modes() {
    let dir = std::env::temp_dir().join(format!("rusttef-package-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("test.tefpkg");
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    for destination in [None, Some(name.as_c_str())] {
        let mut pkg = Package::create(2, destination).unwrap();
        pkg.add(b"data", 2, 8).unwrap();
        assert_eq!(pkg.extract(0).unwrap(), b"data");
        if destination.is_some() {
            pkg.save(141).unwrap();
        } else {
            pkg.save_memory(&path, 141).unwrap();
        }
        drop(pkg);
        let mut opened = Package::open(&path).unwrap();
        assert_eq!(opened.extract(0).unwrap(), b"data");
        opened.verify_signature(141).unwrap();
        opened.verify_pkg().unwrap();
        opened.verify_entry(0).unwrap();
        assert_eq!(opened.save(141), Err(Error::InvalidArgument));
        drop(opened);
        std::fs::remove_file(&path).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
#[ignore = "requires TEF_LUA_PACKAGE and TEF_LUA_ORIGINAL from the legacy build"]
fn original_lualoader_matches_legacy_extraction() {
    let path = std::env::var_os("TEF_LUA_PACKAGE").unwrap();
    let original = std::fs::read(std::env::var_os("TEF_LUA_ORIGINAL").unwrap()).unwrap();
    let pkg = Package::open(Path::new(&path)).unwrap();
    pkg.verify_pkg().unwrap();
    for i in 0..pkg.table.len() {
        pkg.verify_entry(i as u32).unwrap();
    }
    let bytes = pkg.extract(1).unwrap();
    assert_eq!(bytes.len(), original.len());
    assert!(
        bytes == original,
        "the Android ARM64 slot differs from the old loader"
    );
}
