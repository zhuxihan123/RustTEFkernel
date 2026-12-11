//! Validate the entire ARM64 import table before loading a component.
//! SDK imports are writable exported pointer variables, never code addresses.
use std::ffi::c_void;

use object::read::elf::ElfFile64;
use object::{Object, ObjectSection, ObjectSymbol, SectionFlags, SymbolKind, elf};

pub(crate) struct Slot<'a> {
    pub(crate) name: &'a [u8],
    pub(crate) offset: u64,
    pub(crate) value: *const c_void,
}

pub(crate) struct Plan<'a> {
    pub(crate) factory: u64,
    #[cfg(target_os = "android")]
    pub(crate) code: Vec<std::ops::Range<usize>>,
    pub(crate) slots: Vec<Slot<'a>>,
    pub(crate) missing: Vec<&'a str>,
}

#[cfg(all(test, target_os = "android"))]
thread_local! {
    // Only the dedicated integration process loads the real domain.
    pub(crate) static LIVE_DOMAIN:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}

pub(crate) fn kernel_symbol(name: &[u8]) -> Option<*const c_void> {
    #[cfg(target_os = "android")]
    if let Some(address) =
        crate::memdl::symbol(name).or_else(|| crate::runtime::plugins::symbol(name))
    {
        return Some(address);
    }
    // The simulated IL2CPP exports used by unit tests must never count
    // towards compatibility of a real binary.
    #[cfg(all(target_os = "android", not(test)))]
    let live = true;
    #[cfg(all(target_os = "android", test))]
    let live = LIVE_DOMAIN.get();
    #[cfg(target_os = "android")]
    if live
        && let Some(address) = crate::il2cpp::symbol(name).or_else(|| crate::arrays::symbol(name))
    {
        return Some(address);
    }
    crate::il2cpp::game_symbol(name)
        .or_else(|| crate::sdk::symbol(name))
        .or_else(|| crate::package::symbol(name))
        .or_else(|| crate::content::symbol(name))
}

fn sdk_name(name: &str) -> bool {
    name == "get_size_from_patch_type"
        || [
            "memdl_",
            "patchlib_",
            "tefstd_",
            "tefpkg_",
            "terraria_",
            "tpf_",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

pub(crate) fn inspect<'a>(
    bytes: &'a [u8],
    factory: &str,
    extra: impl Fn(&[u8]) -> Option<*const c_void>,
) -> Result<Plan<'a>, String> {
    let file = ElfFile64::<object::LittleEndian>::parse(bytes).map_err(|e| e.to_string())?;
    if file.architecture() != object::Architecture::Aarch64
        || file.kind() != object::ObjectKind::Dynamic
    {
        return Err("expected an Android ARM64 shared library".into());
    }
    let mut entry = None;
    let mut slots = Vec::new();
    let mut missing = Vec::new();
    for symbol in file.dynamic_symbols() {
        if !symbol.is_definition() || !symbol.is_global() {
            continue;
        }
        let Ok(name) = symbol.name() else { continue };
        if name == factory {
            if symbol.kind() != SymbolKind::Text || entry.replace(symbol.address()).is_some() {
                return Err(format!("invalid {factory}"));
            }
            continue;
        }
        // LuaLoader also defines terraria_item_slot_* as its own functions.
        // They share a prefix with SDK imports but must never be patched.
        if symbol.kind() == SymbolKind::Text {
            continue;
        }
        let value = extra(name.as_bytes());
        if value.is_none() && !sdk_name(name) {
            continue;
        }
        let section = symbol
            .section_index()
            .and_then(|i| file.section_by_index(i).ok())
            .ok_or_else(|| format!("missing section for {name}"))?;
        let writable = matches!(section.flags(),SectionFlags::Elf{sh_flags} if sh_flags & u64::from(elf::SHF_WRITE) != 0);
        let inside = symbol
            .address()
            .checked_sub(section.address())
            .and_then(|offset| offset.checked_add(8))
            .is_some_and(|end| end <= section.size());
        if symbol.kind() != SymbolKind::Data
            || symbol.size() != 8
            || !symbol.address().is_multiple_of(8)
            || !writable
            || !inside
            || !matches!(section.name(), Ok(".bss" | ".data"))
        {
            return Err(format!("{name} is not a writable SDK slot"));
        }
        if let Some(value) = value.or_else(|| kernel_symbol(name.as_bytes())) {
            slots.push(Slot {
                name: name.as_bytes(),
                offset: symbol.address(),
                value,
            });
        } else {
            missing.push(name);
        }
    }
    missing.sort_unstable();
    let factory = entry.ok_or_else(|| format!("missing {factory}"))?;
    #[cfg(target_os = "android")]
    let code = {
        use object::{ObjectSegment, SegmentFlags};
        let mut code = Vec::new();
        for segment in file.segments() {
            if matches!(segment.flags(), SegmentFlags::Elf {p_flags} if p_flags & elf::PF_X != 0) {
                let end = segment
                    .address()
                    .checked_add(segment.size())
                    .ok_or("invalid code range")?;
                code.push(segment.address() as usize..end as usize);
            }
        }
        if !code.iter().any(|r| r.contains(&(factory as usize))) {
            return Err("factory is outside the executable segments".into());
        }
        code
    };
    Ok(Plan {
        factory,
        #[cfg(target_os = "android")]
        code,
        slots,
        missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_image_and_unknown_sdk_names() {
        assert!(inspect(b"invalid", "ml_create", |_| None).is_err());
        assert!(kernel_symbol(b"terraria_missing").is_none());
        for name in [
            "tefstd_vector_init",
            "tefpkg_open_readonly",
            "terraria_item_manager_get_item",
        ] {
            assert!(kernel_symbol(name.as_bytes()).is_some());
        }
    }

    #[test]
    #[ignore = "requires TEF_LUA_SAMPLE and TEF_AUDIT_DIR"]
    fn inspect_lualoader_sample() {
        use std::path::PathBuf;
        let sample = PathBuf::from(std::env::var_os("TEF_LUA_SAMPLE").unwrap());
        let path = PathBuf::from(std::env::var_os("TEF_AUDIT_DIR").unwrap());
        std::fs::create_dir_all(&path).unwrap();
        let image = if sample.extension().is_some_and(|ext| ext == "tefpkg") {
            crate::package::Package::open(&sample)
                .unwrap()
                .extract(1)
                .unwrap()
        } else {
            std::fs::read(&sample).unwrap()
        };
        let plan = inspect(&image, "ml_create", |_| None).unwrap();
        let mut all: Vec<&str> = plan
            .slots
            .iter()
            .map(|s| std::str::from_utf8(s.name).unwrap())
            .collect();
        all.extend_from_slice(&plan.missing);
        all.sort_unstable();
        // Both builds report 4.0.0.0 (61). Pin their actual ABI difference.
        assert_eq!(all.len(), 267);
        let cancel = "terraria_item_manager_cancel_accessory_texture";
        assert!(all.contains(&cancel));
        if let Some(original) = std::env::var_os("TEF_LUA_ORIGINAL") {
            let previous = std::fs::read(original).unwrap();
            let old = inspect(&previous, "ml_create", |_| None).unwrap();
            let mut expected: Vec<_> = old
                .slots
                .iter()
                .map(|s| std::str::from_utf8(s.name).unwrap())
                .collect();
            expected.extend_from_slice(&old.missing);
            expected.push(cancel);
            expected.sort_unstable();
            assert_eq!(expected, all);
        }
        assert!(all.contains(&"tefstd_vector_init"));
        assert!(!all.contains(&"terraria_item_slot_create"));
        println!(
            "LuaLoader sample: {} resolved / {} imports",
            plan.slots.len(),
            all.len()
        );
        std::fs::write(path.join("imports.txt"), all.join("\n")).unwrap();
        std::fs::write(path.join("missing.txt"), plan.missing.join("\n")).unwrap();
        std::fs::write(path.join("arm64.so"), &image).unwrap();
    }

    #[test]
    #[ignore = "requires TEF_LUA_ORIGINAL from the legacy build"]
    fn original_lua_imports() {
        let image = std::fs::read(std::env::var_os("TEF_LUA_ORIGINAL").unwrap()).unwrap();
        let plan = inspect(&image, "ml_create", |_| None).unwrap();
        assert!(plan.factory > 0);
        assert!(
            plan.slots
                .iter()
                .all(|s| s.offset != 0 && !s.name.is_empty() && !s.value.is_null())
        );
        assert_eq!(plan.slots.len() + plan.missing.len(), 266);
        println!(
            "LuaLoader: {} resolved / {} missing",
            plan.slots.len(),
            plan.missing.len()
        );
    }
}
