#![allow(unreachable_pub)]
use std::io::{IsTerminal as _, Read};
use std::path::Path;

use anyhow::{Context as _, bail};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt as _};

use crate::cli::args::Args;
use crate::cli::paths::{self, Paths};

const PROVIDER_MODELS: &str = "[\"deepseek-flash\", \"deepseek-v4-flash\", \"deepseek-v4-pro\", \"deepseek-reasoner\"]";
/// The configured models that accept images. The gateway reports this as `vision` on each
/// `GET /v1/models` entry; the control plane uses it to declare image input and to refuse an
/// image sent to a text-only model.
const VISION_MODELS: &str = "[\"deepseek-flash\", \"deepseek-v4-flash\"]";

/// The gateway configuration `setup` writes. The key is already escaped for a TOML string.
fn config_text(proxy_port: u16, admin_port: u16, key: &str) -> String {
    format!(
        "# sandbar gateway configuration. Written by `sandbar setup`; holds the provider key. Keep mode 600.\nlisten_proxy = \"127.0.0.1:{proxy_port}\"\nlisten_admin = \"127.0.0.1:{admin_port}\"\ndefault_ttl_s = 3600\n\n[[provider]]\nname = \"deepseek\"\nbase_url = \"https://api.deepseek.com/v1\"\napi_key = \"{key}\"\nmodels = {PROVIDER_MODELS}\nvision_models = {VISION_MODELS}\nstream_usage = \"include_usage\"\n"
    )
}

/// The key from the input: a bare key, or the `DEEPSEEK_API_KEY:` line of a credentials file.
fn extract_key(text: &str) -> Option<String> {
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("DEEPSEEK_API_KEY:") {
            let v = l["DEEPSEEK_API_KEY:".len()..].trim().trim_matches(['"', '\'']).to_owned();
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    let whole = text.trim().trim_matches(['"', '\'']).to_owned();
    if !whole.is_empty() {
        return Some(whole);
    }
    None
}

fn valid_key(k: &str) -> bool {
    k.len() >= 10 && !k.contains(char::is_whitespace) && !k.contains("REPLACE") && !k.contains("...")
}

pub async fn run(a: Args) -> anyhow::Result<()> {
    a.check(&["key-file", "proxy-port", "admin-port"], &[])?;
    let p = Paths::new()?;
    Paths::refuse_shared_legacy(&p.home)?;
    let text = match a.value("key-file") {
        Some(f) => std::fs::read_to_string(f).with_context(|| format!("cannot read the key file {f}"))?,
        None => {
            if std::io::stdin().is_terminal() {
                bail!("no --key-file and stdin is a terminal: pass --key-file <path> or pipe the key on stdin (never as an argument)");
            }
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).context("cannot read the key from stdin")?;
            s
        }
    };
    let key = extract_key(&text).filter(|k| valid_key(k)).with_context(|| "the input holds no usable key (one line, no spaces; or a DEEPSEEK_API_KEY: line)".to_owned())?;
    let mut ports = p.try_ports()?;
    let proxy_port: u16 = a.value("proxy-port").map(str::to_owned).or_else(|| std::env::var("SANDBAR_GATEWAY_PROXY_PORT").ok()).map(|v| v.trim().parse().context("--proxy-port must be a port")).transpose()?.unwrap_or(ports.gateway_proxy_port);
    let admin_port: u16 = a.value("admin-port").map(str::to_owned).or_else(|| std::env::var("SANDBAR_GATEWAY_ADMIN_PORT").ok()).map(|v| v.trim().parse().context("--admin-port must be a port")).transpose()?.unwrap_or(ports.gateway_admin_port);
    ports.gateway_proxy_port = proxy_port;
    ports.gateway_admin_port = admin_port;
    let key = key.replace('\\', "\\\\").replace('"', "\\\"");
    let toml = config_text(proxy_port, admin_port, &key);
    write_secret(&p.gateway_config(), toml.as_bytes())?;
    // Persist the one port resolution: later `up` runs (and a migration) read this file.
    paths::write_ports(&p.home, &ports)?;

    // What we found. The key is not among it.
    let mode = std::fs::metadata(p.gateway_config())?.permissions().mode() & 0o777;
    println!("key file     {} (mode {:03o}); key present", p.gateway_config().display(), mode);
    println!("gateway      proxy 127.0.0.1:{proxy_port}  admin 127.0.0.1:{admin_port}  provider deepseek");
    println!("data directory {}", p.home.display());
    println!("next: sandbar up");
    Ok(())
}

/// Write a file with mode 600 atomically (temp file created 600, then renamed), directory 700.
fn write_secret(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let dir = path.parent().context("no parent")?;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    let tmp = dir.join(format!(".{}.tmp-{}", path.file_name().unwrap().to_string_lossy(), std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::io::Write::write_all(&mut f, bytes)?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_taken_from_a_bare_line_or_a_credentials_line() {
        assert_eq!(extract_key("sk-abcdefghijklmnop\n"), Some("sk-abcdefghijklmnop".into()));
        assert_eq!(extract_key("a: 1\n  DEEPSEEK_API_KEY: 'sk-zyxwvutsrqponmlk'\nb: 2\n"), Some("sk-zyxwvutsrqponmlk".into()));
        assert!(extract_key("   \n").is_none());
        assert!(!valid_key("REPLACE"));
        assert!(!valid_key("sk-..."));
        assert!(!valid_key("sk-has space-in-it"));
        assert!(valid_key("sk-abcdefghijklmnop"));
    }

    #[test]
    fn the_written_gateway_configuration_names_the_vision_models() {
        let text = config_text(8893, 8894, "sk-test");
        assert!(text.contains("models = [\"deepseek-flash\", \"deepseek-v4-flash\", \"deepseek-v4-pro\", \"deepseek-reasoner\"]"), "{text}");
        assert!(text.contains("vision_models = [\"deepseek-flash\", \"deepseek-v4-flash\"]"), "the image models are configuration, written by setup: {text}");
    }

    #[test]
    fn the_secret_file_is_written_600_in_a_700_directory() {
        let d = crate::test_dir("setup-test");
        let path = d.join("secrets").join("model-gateway.toml");
        write_secret(&path, b"x").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(d.join("secrets")).unwrap().permissions().mode() & 0o777, 0o700);
        write_secret(&path, b"y").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"y");
    }
}
