use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub fn client_with_timeout(timeout: Option<Duration>) -> anyhow::Result<reqwest::Client> {
    static CLIENTS: OnceLock<Mutex<Vec<(Option<Duration>, reqwest::Client)>>> = OnceLock::new();
    let clients = CLIENTS.get_or_init(|| Mutex::new(Vec::new()));
    let mut clients = clients.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, client)) = clients.iter().find(|(t, _)| *t == timeout) {
        return Ok(client.clone());
    }
    let mut builder = reqwest::Client::builder().no_proxy();
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    let client = builder.build().map_err(anyhow::Error::new)?;
    clients.push((timeout, client.clone()));
    Ok(client)
}
