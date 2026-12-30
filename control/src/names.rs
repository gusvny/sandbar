//! The sea-animal names a new session is given. The values are copied from
//! `/Users/example/work/sandbar/sandbar/ui/core/src/names.rs` (the front-end carries the same
//! list); keep the two in step.
#![allow(unreachable_pub)]
use std::collections::BTreeSet;

use rand::seq::SliceRandom;

/// The 80 capitalised, single-word sea-animal names, in the front-end's fixed order.
pub const NAMES: &[&str] = &[
    "Orca", "Dolphin", "Narwhal", "Herring", "Manta", "Beluga",
    "Whale", "Shark", "Salmon", "Tuna", "Cod", "Halibut",
    "Sardine", "Anchovy", "Mackerel", "Trout", "Bass", "Flounder",
    "Sole", "Ray", "Eel", "Squid", "Octopus", "Cuttlefish",
    "Jellyfish", "Starfish", "Urchin", "Anemone", "Coral", "Sponge",
    "Lobster", "Crab", "Shrimp", "Prawn", "Oyster", "Mussel",
    "Clam", "Scallop", "Abalone", "Seahorse", "Puffer", "Swordfish",
    "Marlin", "Barracuda", "Grouper", "Snapper", "Wrasse", "Parrotfish",
    "Angelfish", "Butterflyfish", "Clownfish", "Goby", "Blenny", "Tilapia",
    "Piranha", "Catfish", "Sturgeon", "Paddlefish", "Gar", "Haddock",
    "Pollock", "Hake", "Mullet", "Bream", "Perch", "Carp",
    "Minnow", "Tadpole", "Turtle", "Seal", "Walrus", "Otter",
    "Penguin", "Albatross", "Gull", "Cormorant", "Pelican", "Puffin",
    "Krill", "Plankton",
];

/// A title has at most this many characters.
pub const MAX_TITLE_CHARS: usize = 60;

/// A person's title, trimmed; empty and over-long titles are refused by name.
pub fn validate_title(raw: &str) -> Result<String, String> {
    let title = raw.trim();
    let chars = title.chars().count();
    if chars == 0 {
        return Err("a session title must not be empty".to_owned());
    }
    if chars > MAX_TITLE_CHARS {
        return Err(format!("a session title has at most {MAX_TITLE_CHARS} characters; this one has {chars}"));
    }
    Ok(title.to_owned())
}

/// A generated title that is not in `used`. While any sea-animal name is free it is drawn
/// uniformly at random among those; once all are taken, the first name gets the lowest free
/// suffix ("Orca 2", "Orca 3", ...).
pub fn generate(used: &BTreeSet<String>) -> String {
    let free: Vec<&str> = NAMES.iter().copied().filter(|name| !used.contains(*name)).collect();
    if !free.is_empty() {
        return (*free.choose(&mut rand::thread_rng()).expect("a non-empty list has a random element")).to_owned();
    }
    lowest_numbered(used)
}

/// The lowest free numbered name, starting from the first sea-animal name. Public so a
/// refusal can offer the same name the next generated title would use.
pub fn lowest_numbered(used: &BTreeSet<String>) -> String {
    let base = NAMES[0];
    let mut n = 2u64;
    loop {
        let candidate = format!("{base} {n}");
        if !used.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_the_front_ends_unique_capitalised_one_word_list() {
        assert_eq!(NAMES.len(), 80);
        let mut all: Vec<&str> = NAMES.to_vec();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), NAMES.len(), "duplicate names");
        assert!(NAMES.iter().all(|n| n.chars().next().is_some_and(char::is_uppercase) && !n.contains(' ')));
    }

    #[test]
    fn every_name_is_unique_starts_uppercase_and_has_no_space() {
        for (i, name) in NAMES.iter().enumerate() {
            assert!(
                name.chars().next().is_some_and(char::is_uppercase),
                "{name:?} does not start with an uppercase letter"
            );
            assert!(!name.contains(' '), "{name:?} contains a space");
            assert!(!NAMES[..i].contains(name), "{name:?} appears more than once");
        }
    }

    #[test]
    fn a_generated_name_is_free_and_the_numbered_fallback_uses_the_lowest_free_suffix() {
        let mut used = BTreeSet::new();
        let first = generate(&used);
        assert!(NAMES.contains(&first.as_str()), "{first}");
        used.insert(first.clone());
        let second = generate(&used);
        assert!(NAMES.contains(&second.as_str()));
        assert_ne!(first, second);

        used.extend(NAMES.iter().map(|n| (*n).to_owned()));
        assert_eq!(generate(&used), "Orca 2");
        used.insert("Orca 2".to_owned());
        assert_eq!(generate(&used), "Orca 3");
        used.insert("Orca 4".to_owned());
        assert_eq!(generate(&used), "Orca 3", "the lowest free number, not one past the highest");
    }

    #[test]
    fn a_persons_title_is_trimmed_and_limited_to_sixty_characters() {
        assert_eq!(validate_title("  Harbor Seal  ").unwrap(), "Harbor Seal");
        assert!(validate_title("   ").unwrap_err().contains("empty"));
        assert!(validate_title(&"x".repeat(60)).is_ok());
        let long = "x".repeat(61);
        let e = validate_title(&long).unwrap_err();
        assert!(e.contains("60") && e.contains("61"), "{e}");
        assert!(validate_title(&"海".repeat(60)).is_ok(), "the limit counts characters, not bytes");
        assert!(validate_title(&"海".repeat(61)).is_err());
    }
}
