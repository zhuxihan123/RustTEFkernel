//! Write the single, uncompressed TEFP v2 package used by the Android ABI test.

use siphasher::sip::SipHasher24;
use std::fs;
use std::hash::Hasher;
use std::path::Path;

const HEADER_KEY: (u64, u64) = (0x0318030920211212, 0x49204c6f76652059);
const ENTRY_KEY: (u64, u64) = (0x6f75000000000000, 0xe5b08fe9b9ac);

fn hash((a, b): (u64, u64), head: &[u8], tail: &[u8]) -> [u8; 8] {
    let mut hasher = SipHasher24::new_with_keys(a, b);
    hasher.write(head);
    hasher.write(tail);
    hasher.finish().to_le_bytes()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut image = fs::read(args.next().ok_or("expected an Android Loader .so")?)?;
    let dest = args.next().ok_or("expected a fixture directory")?;
    let root = Path::new(&dest);
    let size = u32::try_from(image.len())?.to_le_bytes();

    // tefpkg_header_t followed by an empty slot 0 and the Loader in slot 1.
    let mut header = [0u8; 52];
    let mut entries = [0u8; 68];
    header[..6].copy_from_slice(b"TEFP\0\x02");
    header[6] = 1;
    header[8] = 2;
    header[12] = (header.len() + entries.len()) as u8;
    header[16..20].copy_from_slice(&size);
    let loader = &mut entries[34..];
    loader[0] = 1;
    loader[8..12].copy_from_slice(&size);
    loader[12..16].copy_from_slice(&size);
    let checksum = hash(ENTRY_KEY, &image, loader);
    loader[16..24].copy_from_slice(&checksum);
    let checksum = hash(HEADER_KEY, &header[..28], &[]);
    header[28..36].copy_from_slice(&checksum);
    let content = hash(ENTRY_KEY, &header[..36], &entries);
    header[36..44].copy_from_slice(&content);
    let keys = (
        u64::from_le_bytes(hash(HEADER_KEY, b"test.lua", &[])),
        u64::from_le_bytes(hash(ENTRY_KEY, b"test.lua", &[])),
    );
    let signature = hash(keys, &header[..44], &entries);
    header[44..].copy_from_slice(&signature);

    for kind in ["plugin", "module", "modloader/pkg", "mods/test.lua"] {
        fs::create_dir_all(root.join(kind))?;
    }
    fs::write(root.join("plugin/enables.txt"), [])?;
    fs::write(root.join("module/enables.txt"), [])?;
    fs::write(root.join("modloader/enables.txt"), "test.lua\n")?;
    fs::write(
        root.join("mods/test.lua/enables.txt"),
        "efmod.test.town_npc\nlzup.lua.creativemenu\n",
    )?;
    let mut package = Vec::from(header);
    package.extend_from_slice(&entries);
    package.append(&mut image);
    fs::write(root.join("modloader/pkg/test.lua.tefpkg"), package)?;
    Ok(())
}
