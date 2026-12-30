#![allow(unreachable_pub)]
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex as StdMutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub id: u64,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<String>,
    pub queued_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldQueue {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub rows: Vec<Held>,
}

impl HeldQueue {
    pub fn view(&self) -> Value {
        json!({ "queue": self.rows, "revision": self.revision })
    }

    fn bump(&mut self) {
        self.revision += 1;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueFault {
    RowMissing,
    NotAnOrder,
    Store(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claimed {
    Row(Held),
    Taken,
    Missing,
}

pub fn queue_path(data_dir: &Path, session_id: &str) -> PathBuf {
    sandbar_agent::sandbox::session_control_dir(data_dir, session_id).join("queue.json")
}

fn the_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn sending() -> &'static StdMutex<BTreeSet<(String, u64)>> {
    static SENDING: OnceLock<StdMutex<BTreeSet<(String, u64)>>> = OnceLock::new();
    SENDING.get_or_init(|| StdMutex::new(BTreeSet::new()))
}

fn load(path: &Path) -> Result<HeldQueue, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HeldQueue::default()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    serde_json::from_str(&text).map_err(|e| format!("{} is not a session queue this version reads ({e}); nothing was written over it", path.display()))
}

fn save(path: &Path, queue: &HeldQueue) -> Result<(), String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let text = serde_json::to_vec_pretty(queue).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot move {} over {}: {e}", tmp.display(), path.display()))
}

pub async fn read(data_dir: &Path, session_id: &str) -> HeldQueue {
    let _guard = the_lock().lock().await;
    match load(&queue_path(data_dir, session_id)) {
        Ok(queue) => queue,
        Err(e) => {
            eprintln!("[sessions] the queue of session {session_id} cannot be read: {e}");
            HeldQueue::default()
        }
    }
}

pub async fn hold(data_dir: &Path, session_id: &str, text: String, attachments: Vec<String>) -> Result<HeldQueue, String> {
    let _guard = the_lock().lock().await;
    let path = queue_path(data_dir, session_id);
    let mut queue = load(&path)?;
    queue.next_id += 1;
    queue.rows.push(Held { id: queue.next_id, text, attachments, queued_at: crate::store::now() });
    queue.bump();
    save(&path, &queue)?;
    Ok(queue)
}

pub async fn change<F>(data_dir: &Path, session_id: &str, change: F) -> Result<HeldQueue, QueueFault>
where
    F: FnOnce(&mut HeldQueue) -> Result<(), QueueFault>,
{
    let _guard = the_lock().lock().await;
    let path = queue_path(data_dir, session_id);
    let mut queue = load(&path).map_err(QueueFault::Store)?;
    change(&mut queue)?;
    queue.bump();
    save(&path, &queue).map_err(QueueFault::Store)?;
    Ok(queue)
}

pub fn edit(queue: &mut HeldQueue, id: u64, text: String) -> Result<(), QueueFault> {
    let row = queue.rows.iter_mut().find(|r| r.id == id).ok_or(QueueFault::RowMissing)?;
    row.text = text;
    Ok(())
}

pub fn delete(queue: &mut HeldQueue, id: u64) -> Result<(), QueueFault> {
    let before = queue.rows.len();
    queue.rows.retain(|r| r.id != id);
    if queue.rows.len() == before {
        return Err(QueueFault::RowMissing);
    }
    Ok(())
}

pub fn order(queue: &mut HeldQueue, ids: &[u64]) -> Result<(), QueueFault> {
    let mut ordered = Vec::with_capacity(queue.rows.len());
    for id in ids {
        let row = queue.rows.iter().find(|r| r.id == *id).ok_or(QueueFault::NotAnOrder)?.clone();
        ordered.push(row);
    }
    if ordered.len() != queue.rows.len() {
        return Err(QueueFault::NotAnOrder);
    }
    queue.rows = ordered;
    Ok(())
}

pub fn discard(queue: &mut HeldQueue) -> Result<(), QueueFault> {
    queue.rows.clear();
    Ok(())
}

pub async fn claim(data_dir: &Path, session_id: &str, id: u64) -> Result<Claimed, String> {
    let _guard = the_lock().lock().await;
    let key = (session_id.to_owned(), id);
    if !sending().lock().unwrap().insert(key.clone()) {
        return Ok(Claimed::Taken);
    }
    let claimed: Result<Claimed, String> = match load(&queue_path(data_dir, session_id)) {
        Ok(queue) => Ok(queue.rows.iter().find(|r| r.id == id).cloned().map(Claimed::Row).unwrap_or(Claimed::Missing)),
        Err(e) => Err(e),
    };
    if !matches!(claimed, Ok(Claimed::Row(_))) {
        sending().lock().unwrap().remove(&key);
    }
    claimed
}

pub async fn release(data_dir: &Path, session_id: &str, row: &Held, sent: bool) {
    let _guard = the_lock().lock().await;
    sending().lock().unwrap().remove(&(session_id.to_owned(), row.id));
    if !sent {
        return;
    }
    let path = queue_path(data_dir, session_id);
    let mut queue = match load(&path) {
        Ok(queue) => queue,
        Err(e) => {
            eprintln!("[sessions] session {session_id} still holds message {} the turn took: {e}", row.id);
            return;
        }
    };
    let before = queue.rows.len();
    queue.rows.retain(|r| !(r.id == row.id && r.text == row.text && r.attachments == row.attachments));
    if queue.rows.len() == before {
        return;
    }
    queue.bump();
    if let Err(e) = save(&path, &queue) {
        eprintln!("[sessions] session {session_id} still holds message {} the turn took: {e}", row.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_queue_is_held_for_its_session_and_read_back_after_the_process_forgets_it() {
        let d = crate::test_dir("session-queue-hold");
        let (data, id) = (d.as_path(), "261213-h0ld");
        assert!(read(data, id).await.rows.is_empty(), "a session that never queued anything has an empty queue");
        let queue = hold(data, id, "go left".into(), vec![]).await.unwrap();
        assert_eq!(queue.view()["revision"], json!(1));
        assert_eq!((queue.rows[0].id, queue.rows[0].text.as_str()), (1, "go left"));
        assert!(!queue.rows[0].queued_at.is_empty(), "the row says when it was queued");
        let queue = hold(data, id, "and this".into(), vec!["p1".into()]).await.unwrap();
        assert_eq!(queue.rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![1, 2], "ids count up and are never reused");
        assert_eq!(queue.rows[1].attachments, vec!["p1".to_owned()]);
        let again = read(data, id).await;
        assert_eq!(again, queue, "the file holds what was held: nothing lives in a window or a process");
        assert!(queue_path(data, id).is_file());
        assert!(read(data, "261213-0th3").await.rows.is_empty(), "another session's queue is its own");
    }

    #[tokio::test]
    async fn rows_are_edited_reordered_deleted_and_discarded_on_the_server_and_ids_are_never_reused() {
        let d = crate::test_dir("session-queue-change");
        let (data, id) = (d.as_path(), "261213-chAn");
        for text in ["one", "two", "three"] {
            hold(data, id, text.into(), vec![]).await.unwrap();
        }
        let queue = change(data, id, |q| edit(q, 3, "three, edited".into())).await.unwrap();
        assert_eq!(queue.rows[2].text, "three, edited");
        assert_eq!(queue.view()["revision"], json!(4), "every change counts");
        assert_eq!(change(data, id, |q| edit(q, 9, "nowhere".into())).await.unwrap_err(), QueueFault::RowMissing);
        assert_eq!(change(data, id, |q| order(q, &[2, 9])).await.unwrap_err(), QueueFault::NotAnOrder, "an order that is not the held rows is refused");
        let queue = change(data, id, |q| order(q, &[2, 3, 1])).await.unwrap();
        assert_eq!(queue.rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![2, 3, 1]);
        let queue = change(data, id, |q| delete(q, 1)).await.unwrap();
        assert_eq!(queue.rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(change(data, id, |q| delete(q, 1)).await.unwrap_err(), QueueFault::RowMissing, "a row nobody holds cannot be deleted twice");
        let queue = hold(data, id, "four".into(), vec![]).await.unwrap();
        assert_eq!(queue.rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![2, 3, 4], "a deleted row's id is not given out again");
        let queue = change(data, id, |q| discard(q)).await.unwrap();
        assert!(queue.rows.is_empty());
        assert!(read(data, id).await.rows.is_empty());
    }

    #[tokio::test]
    async fn a_row_claimed_for_a_turn_is_taken_once_and_leaves_the_file_only_once_the_turn_has_it() {
        let d = crate::test_dir("session-queue-claim");
        let (data, id) = (d.as_path(), "261213-clAm");
        hold(data, id, "go left".into(), vec![]).await.unwrap();
        hold(data, id, "and this".into(), vec![]).await.unwrap();
        let Claimed::Row(row) = claim(data, id, 1).await.unwrap() else { panic!("the head is held") };
        assert_eq!(row.text, "go left");
        assert_eq!(claim(data, id, 1).await.unwrap(), Claimed::Taken, "a second window asking for the same row is told it is on its way");
        assert_eq!(claim(data, id, 9).await.unwrap(), Claimed::Missing);
        assert_eq!(read(data, id).await.rows.len(), 2, "the claim alone takes nothing out: the turn does not have the message yet");
        release(data, id, &row, false).await;
        assert_eq!(read(data, id).await.rows.len(), 2, "a turn that could not take it leaves the row held");
        let Claimed::Row(row) = claim(data, id, 1).await.unwrap() else { panic!("it can be asked for again") };
        release(data, id, &row, true).await;
        let after = read(data, id).await;
        assert_eq!(after.rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![2], "the turn has it: the row is out of the file");
        assert_eq!(after.view()["revision"], json!(3));
        assert_eq!(claim(data, id, 1).await.unwrap(), Claimed::Missing, "and cannot be posted twice");
    }

    #[tokio::test]
    async fn a_row_edited_while_its_old_words_were_posted_keeps_the_new_words() {
        let d = crate::test_dir("session-queue-claim-edit");
        let (data, id) = (d.as_path(), "261213-cLem");
        hold(data, id, "first thought".into(), vec![]).await.unwrap();
        let Claimed::Row(row) = claim(data, id, 1).await.unwrap() else { panic!("held") };
        change(data, id, |q| edit(q, 1, "second thought".into())).await.unwrap();
        release(data, id, &row, true).await;
        let after = read(data, id).await;
        assert_eq!(after.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["second thought"], "the turn took the old words; the person's edit is still theirs to send");
    }

    #[tokio::test]
    async fn a_file_this_version_cannot_read_is_left_as_it_is_and_the_change_refuses() {
        let d = crate::test_dir("session-queue-unreadable");
        let (data, id) = (d.as_path(), "261213-bAdF");
        let path = queue_path(data, id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        assert!(read(data, id).await.rows.is_empty(), "it reads as nothing held");
        let refused = hold(data, id, "go left".into(), vec![]).await.unwrap_err();
        assert!(refused.contains("nothing was written over it"), "{refused}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json", "the file is as it was");
    }
}
