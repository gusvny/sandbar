#![allow(unreachable_pub)]

#[cfg(target_os = "macos")]
pub fn save_as(source: &std::path::Path, name: &str, title: &str) -> Option<std::path::PathBuf> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSSavePanel};
    use objc2_foundation::{NSString, NSURL};

    let mtm = MainThreadMarker::new()?;
    let panel = NSSavePanel::savePanel(mtm);
    panel.setTitle(Some(&NSString::from_str(title)));
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanCreateDirectories(true);
    if let Some(dir) = source.parent().and_then(|p| NSURL::from_file_path(p)) {
        panel.setDirectoryURL(Some(&dir));
    }
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let path = panel.URL()?.path()?;
    Some(std::path::PathBuf::from(path.to_string()))
}

#[cfg(not(target_os = "macos"))]
pub fn save_as(_source: &std::path::Path, _name: &str, _title: &str) -> Option<std::path::PathBuf> {
    None
}

pub fn copy_to(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<u64> {
    std::fs::copy(source, target)
}
