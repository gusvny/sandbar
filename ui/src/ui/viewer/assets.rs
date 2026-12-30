pub struct Embedded {
    pub name: &'static str,
    pub bytes: &'static [u8],
}

macro_rules! embed {
    ($($name:literal),* $(,)?) => {
        &[$(Embedded { name: $name, bytes: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/viewer/assets/", $name)) },)*]
    };
}

pub static ALL: &[Embedded] = sandbar_ui_core::viewer_asset_names!(embed);

pub fn bytes(name: &str) -> Option<&'static [u8]> {
    ALL.binary_search_by(|entry| entry.name.cmp(name)).ok().map(|at| ALL[at].bytes)
}

pub fn total_bytes() -> usize {
    ALL.iter().map(|entry| entry.bytes.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sandbar_ui_core::viewer::assets as list;

    #[test]
    fn every_listed_file_is_in_the_bundle() {
        assert_eq!(ALL.len(), list::NAMES.len());
        assert!(ALL.len() > 300, "{}:embedded", ALL.len());
        for entry in ALL {
            assert!(!entry.bytes.is_empty(), "{}:empty", entry.name);
        }
        for name in list::NAMES {
            assert!(bytes(name).is_some(), "{name}:no-bytes");
        }
        assert!(total_bytes() > 8_000_000, "{}:bytes", total_bytes());
    }

    #[test]
    fn the_bundle_holds_the_libraries_the_page_loads() {
        for (name, marker) in [("ooxml/docx_parser_bg.wasm", &b"\0asm"[..]), ("ooxml/xlsx_parser_bg.wasm", &b"\0asm"[..]), ("ooxml/pptx_parser_bg.wasm", &b"\0asm"[..]), ("pdfjs/wasm/openjpeg.wasm", &b"\0asm"[..]), ("pdfjs/wasm/jbig2.wasm", &b"\0asm"[..]), ("three/three.module.js", b"import".as_slice()), ("three/three.core.js", b"REVISION".as_slice()), ("pdfjs/pdf.mjs", b"GlobalWorkerOptions".as_slice()), ("pdfjs/pdf.worker.mjs", b"WorkerMessageHandler".as_slice())] {
            let Some(found) = bytes(name) else { panic!("{name}:absent") };
            assert!(found.starts_with(marker) || found.windows(marker.len()).any(|w| w == marker), "{name}:wrong-library({:?})", String::from_utf8_lossy(marker));
        }
        assert!(bytes("three/three.core.js").unwrap().len() > 300_000);
        assert!(bytes("pdfjs/pdf.worker.mjs").unwrap().len() > 1_000_000);
        assert!(list::NAMES.iter().filter(|n| n.starts_with("pdfjs/cmaps/")).count() > 150);
    }
}
