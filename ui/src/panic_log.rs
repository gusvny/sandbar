use std::io::Write;
use std::path::{Path, PathBuf};

pub fn install(log: PathBuf) {
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(|s| s.as_str()))
            .unwrap_or("(no message)");
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "(unknown location)".to_owned());
        let entry = format!(
            "{} sandbar-ui panic: {message}\n  at {location}\n{}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            std::backtrace::Backtrace::force_capture()
        );
        if append(&log, &entry).is_err() {
            eprintln!("{entry}");
        }
    }));
}

fn append(log: &Path, entry: &str) -> std::io::Result<()> {
    if let Some(parent) = log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    file.write_all(entry.as_bytes())
}
