#![allow(unreachable_pub)]

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Resident {
    pub rss_bytes: u64,
    pub footprint_bytes: Option<u64>,
}

impl Resident {
    pub fn rss_mb(&self) -> u64 {
        self.rss_bytes / (1024 * 1024)
    }

    pub fn footprint_mb(&self) -> Option<u64> {
        self.footprint_bytes.map(|b| b / (1024 * 1024))
    }
}

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

pub fn mark_start() {
    let _ = STARTED.set(std::time::Instant::now());
}

pub fn uptime() -> std::time::Duration {
    STARTED.get_or_init(std::time::Instant::now).elapsed()
}

pub fn resident() -> Resident {
    #[cfg(target_os = "macos")]
    {
        let mut ri = std::mem::MaybeUninit::<libc::rusage_info_v0>::zeroed();
        let r = unsafe { libc::proc_pid_rusage(std::process::id() as libc::c_int, libc::RUSAGE_INFO_V0, ri.as_mut_ptr().cast::<libc::rusage_info_t>()) };
        if r != 0 {
            return Resident::default();
        }
        let ri = unsafe { ri.assume_init() };
        return Resident { rss_bytes: ri.ri_resident_size, footprint_bytes: Some(ri.ri_phys_footprint) };
    }
    #[cfg(target_os = "linux")]
    {
        let mut r = Resident::default();
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(kb) = line.strip_prefix("VmRSS:") {
                    let kb = kb.trim().trim_end_matches("kB").trim();
                    if let Ok(kb) = kb.parse::<u64>() {
                        r.rss_bytes = kb * 1024;
                    }
                    break;
                }
            }
        }
        return r;
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Resident::default()
    }
}

pub fn status_json(resident: Resident, db: crate::store::DbConnections, events: &crate::events::EventLog, uptime_s: u64) -> serde_json::Value {
    serde_json::json!({
        "rss_bytes": resident.rss_bytes,
        "rss_mb": resident.rss_mb(),
        "footprint_bytes": resident.footprint_bytes,
        "footprint_mb": resident.footprint_mb(),
        "uptime_s": uptime_s,
        "db": { "open": db.open, "idle": db.idle, "waiting": db.waiting, "cap": db.cap },
        "event_log": {
            "len": events.len(),
            "first_id": events.first_id(),
            "cap": crate::events::MAX_EVENTS,
            "bytes": events.bytes(),
            "byte_cap": crate::events::MAX_BYTES,
        },
    })
}

pub fn line(memory: &serde_json::Value) -> String {
    let rss_mb = memory["rss_mb"].as_u64().unwrap_or(0);
    let footprint = memory["footprint_mb"].as_u64().map(|mb| format!("  footprint {mb} MB")).unwrap_or_default();
    let len = memory.pointer("/event_log/len").and_then(serde_json::Value::as_u64).unwrap_or(0);
    let bytes = memory.pointer("/event_log/bytes").and_then(serde_json::Value::as_u64).unwrap_or(0);
    let cap = memory.pointer("/event_log/cap").and_then(serde_json::Value::as_u64).unwrap_or(0);
    let first = memory.pointer("/event_log/first_id").and_then(serde_json::Value::as_u64).unwrap_or(0);
    let uptime_s = memory["uptime_s"].as_u64().unwrap_or(0);
    let db_cap = memory.pointer("/db/cap").and_then(serde_json::Value::as_u64).unwrap_or(0);
    let db = if db_cap > 0 {
        let open = memory.pointer("/db/open").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let idle = memory.pointer("/db/idle").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let waiting = memory.pointer("/db/waiting").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let held = if waiting > 0 { format!(", {waiting} waiting") } else { String::new() };
        format!("  db connections {open} of {db_cap} open ({idle} idle{held})")
    } else {
        String::new()
    };
    format!(
        "memory         control plane rss {rss_mb} MB{footprint}{db}  event log {len} events ({} KB, cap {cap}, oldest id {first})  up {}",
        bytes / 1024,
        hms(uptime_s)
    )
}

fn hms(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, m) => format!("{m}m {s}s"),
        (h, m) => format!("{h}h {m}m {s}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernel_answers_with_this_process_resident_memory() {
        let r = resident();
        assert!(r.rss_bytes >= 1024 * 1024, "a running test process holds at least a megabyte: {:?}", r);
        #[cfg(target_os = "macos")]
        assert!(r.footprint_bytes.is_some_and(|f| f > 0), "the footprint is read on macOS: {:?}", r);
        #[cfg(not(target_os = "macos"))]
        assert!(r.footprint_bytes.is_none());
    }

    #[test]
    fn the_status_object_and_its_line_name_both_figures_and_the_log() {
        let events = crate::events::EventLog::new();
        events.push("261222-0MTr", "task", serde_json::json!({"state": "open"}));
        let cap = crate::store::READ_POOL_MAX + 1;
        let j = status_json(Resident { rss_bytes: 157 * 1024 * 1024 + 512 * 1024, footprint_bytes: Some(160 * 1024 * 1024) }, crate::store::DbConnections { open: 9, idle: 8, waiting: 0, cap }, &events, 3_725);
        assert_eq!(j["rss_mb"], 157);
        assert_eq!(j["footprint_mb"], 160);
        assert_eq!(j["event_log"]["len"], 1);
        assert_eq!(j["event_log"]["first_id"], 1);
        assert_eq!(j["event_log"]["cap"], crate::events::MAX_EVENTS);
        assert_eq!(j["db"], serde_json::json!({ "open": 9, "idle": 8, "waiting": 0, "cap": cap }));
        let shown = line(&j);
        assert!(shown.starts_with(&format!("memory         control plane rss 157 MB  footprint 160 MB  db connections 9 of {cap} open (8 idle)  event log 1 events (")) && shown.ends_with("oldest id 1)  up 1h 2m 5s"), "{shown}");
        let stuck = status_json(Resident { rss_bytes: 1024 * 1024, footprint_bytes: None }, crate::store::DbConnections { open: cap, idle: 0, waiting: 12, cap }, &events, 60);
        let shown = line(&stuck);
        assert!(shown.contains(&format!("db connections {cap} of {cap} open (0 idle, 12 waiting)")), "{shown}");
        let old = serde_json::json!({});
        assert_eq!(line(&old), "memory         control plane rss 0 MB  event log 0 events (0 KB, cap 0, oldest id 0)  up 0s");
    }
}
