//! Task ids: `yymmdd-` + 4 characters from [0-9A-Za-z]. The id is the primary key, so a
//! collision is an insert error and the caller redraws.
#![allow(unreachable_pub)]
use rand::Rng;

const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// The calendar part in UTC (the same clock the store uses for timestamps).
pub fn date_prefix(now: chrono::DateTime<chrono::Utc>) -> String {
    now.format("%y%m%d").to_string()
}

/// Draw the four random characters.
pub fn random_suffix() -> String {
    let mut rng = rand::thread_rng();
    (0..4).map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char).collect()
}

/// A full id for "now".
pub fn new_task_id() -> String {
    format!("{}-{}", date_prefix(chrono::Utc::now()), random_suffix())
}

/// The shape check used by the API router: exactly six digits, a dash, four from the alphabet.
pub fn is_valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 11
        && b[..6].iter().all(u8::is_ascii_digit)
        && b[6] == b'-'
        && b[7..].iter().all(|c| ALPHABET.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape() {
        for _ in 0..200 {
            let id = new_task_id();
            assert!(is_valid_id(&id), "{id}");
            assert_eq!(id.split('-').next().unwrap().len(), 6);
        }
        assert!(!is_valid_id("251129-aB3"));
        assert!(!is_valid_id("251129-aB3-"));
        assert!(!is_valid_id("2511_9-aB3d"));
        assert!(!is_valid_id("251129-aB3-"));
        assert!(!is_valid_id("251129-aB_d"));
    }

    #[test]
    fn two_draws_differ_and_letters_and_digits_only() {
        let a = new_task_id();
        let b = new_task_id();
        assert_ne!(a, b);
        assert!(a[7..].bytes().all(|c| c.is_ascii_alphanumeric()));
    }
}
