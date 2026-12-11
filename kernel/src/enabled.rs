//! Both legacy readers used fgets(line, 256, ...). A long line therefore
//! becomes multiple records, including when the newline is the 256th byte.
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

pub(crate) fn list(directory: &Path) -> io::Result<Vec<String>> {
    let file = crate::open_file(&directory.join("enables.txt"))?;
    parse(BufReader::new(file))
}

pub(crate) fn mods(directory: &Path) -> io::Result<Vec<String>> {
    match list(directory) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        result => result,
    }
}

fn parse(mut input: impl BufRead) -> io::Result<Vec<String>> {
    let mut ids = Vec::new();
    let mut record = Vec::with_capacity(255);
    loop {
        record.clear();
        if input.by_ref().take(255).read_until(b'\n', &mut record)? == 0 {
            return Ok(ids);
        }
        let id = record
            .split(|b| matches!(b, 0 | b'\r' | b'\n'))
            .next()
            .unwrap_or_default();
        if matches!(id.first(), None | Some(b'#' | b';')) {
            continue;
        }
        let id = std::str::from_utf8(id).map_err(io::Error::other)?;
        // A manifest ID is one component. Never join an absolute path to the Manager root.
        if matches!(id, "." | "..") || id.contains(['/', '\\', ':']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid package ID",
            ));
        }
        ids.push(id.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comments_spaces_duplicates_and_crlf() {
        let bytes = b"#comment\r\n;comment\n\n #literal \nefmod.test.town_npc\r\nlzup.lua.creativemenu\0ignored\nlzup.lua.creativemenu";
        assert_eq!(
            parse(&bytes[..]).unwrap(),
            [
                " #literal ",
                "efmod.test.town_npc",
                "lzup.lua.creativemenu",
                "lzup.lua.creativemenu"
            ]
        );
    }
    #[test]
    fn preserves_legacy_record_boundary() {
        let id = "x".repeat(255);
        assert_eq!(
            parse(format!("{id}next\n{id}\n").as_bytes()).unwrap(),
            [id.clone(), "next".into(), id]
        );
    }
    #[test]
    fn rejects_path_components() {
        for id in ["../pkg", "a/b", r"x\z", "..", "c:"] {
            assert!(parse(id.as_bytes()).is_err());
        }
    }
    #[test]
    fn absent_mod_list_is_empty() {
        let missing = std::env::temp_dir().join("rusttef-nonexistent-dir");
        assert!(list(&missing).is_err());
        assert!(mods(&missing).unwrap().is_empty());
    }
}
