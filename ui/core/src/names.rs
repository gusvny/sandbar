//! The names a session can be given: sea animals, capitalised, one word. The server names
//! new sessions from this list (avoiding names already used by the project's open
//! sessions); the front-end carries the same list so it can name a session itself when the
//! control plane is older than that change.

pub const NAMES: &[&str] = &[
    "Orca", "Dolphin", "Narwhal", "Herring", "Manta", "Beluga", "Whale", "Shark",
    "Salmon", "Tuna", "Cod", "Halibut", "Sardine", "Anchovy", "Mackerel", "Trout",
    "Bass", "Flounder", "Sole", "Ray", "Eel", "Squid", "Octopus", "Cuttlefish",
    "Jellyfish", "Starfish", "Urchin", "Anemone", "Coral", "Sponge", "Lobster", "Crab",
    "Shrimp", "Prawn", "Oyster", "Mussel", "Clam", "Scallop", "Abalone", "Seahorse",
    "Puffer", "Swordfish", "Marlin", "Barracuda", "Grouper", "Snapper", "Wrasse", "Parrotfish",
    "Angelfish", "Butterflyfish", "Clownfish", "Goby", "Blenny", "Tilapia", "Piranha", "Catfish",
    "Sturgeon", "Paddlefish", "Gar", "Haddock", "Pollock", "Hake", "Mullet", "Bream",
    "Perch", "Carp", "Minnow", "Tadpole", "Turtle", "Seal", "Walrus", "Otter",
    "Penguin", "Albatross", "Gull", "Cormorant", "Pelican", "Puffin", "Krill", "Plankton",
    "Tang", "Triggerfish", "Lionfish", "Pufferfish", "Sunfish", "Moonfish", "Needlefish", "Swordtail",
    "Guppy", "Molly", "Platy", "Danio", "Barb", "Rasbora", "Tetra", "Loach",
    "Gourami", "Betta", "Oscar", "Discus", "Arowana", "Lungfish", "Coelacanth", "Sawfish",
    "Guitarfish", "Skate", "Chimaera", "Hagfish", "Lamprey", "Lancetfish", "Oarfish", "Viperfish",
    "Anglerfish", "Fangtooth", "Grenadier", "Rattail", "Sablefish", "Rockfish", "Wolffish", "Sculpin",
    "Blobfish", "Snailfish", "Icefish", "Toothfish", "Croaker", "Drum", "Weakfish", "Spadefish",
    "Lookdown", "Pompano", "Amberjack", "Trevally", "Jack", "Bonito", "Wahoo", "Sailfish",
    "Spearfish", "Sardinella", "Sprat", "Shad", "Porpoise", "Manatee", "Dugong", "Boto",
    "Vaquita", "Bowhead", "Finback", "Humpback", "Minke", "Sei", "Bryde", "Sperm",
    "Beaked", "Pilot", "Melon", "Right", "Gray", "Blue", "Crabeater", "Nautilus",
    "Cowrie", "Conch", "Whelk", "Limpet", "Cockle", "Geoduck", "Shipworm", "Nudibranch",
    "Argonaut", "Spirula", "Volute", "Mitre", "Auger", "Turban", "Chiton", "Tellin",
    "Sepia", "Bobtail", "Ramshorn", "Barnacle", "Copepod", "Amphipod", "Isopod", "Mysid",
    "Decapod", "Stomatopod", "Horseshoe", "Yeti", "Squat", "Seed", "Cladoceran", "Gannet",
    "Booby", "Frigatebird", "Tropicbird", "Shearwater", "Petrel", "Fulmar", "Kittiwake", "Tern",
    "Skua", "Auk", "Guillemot", "Razorbill", "Murre", "Dovekie", "Loon", "Grebe",
    "Eider", "Scoter", "Merganser", "Osprey", "Oystercatcher", "Curlew", "Godwit", "Sanderling",
    "Dunlin", "Plover", "Turnstone", "Phalarope", "Avocet",
];

pub fn pick(used: &std::collections::BTreeSet<String>) -> &'static str {
    let mut free: Vec<&'static str> = NAMES.iter().copied().filter(|n| !used.contains(*n)).collect();
    if free.is_empty() {
        return NAMES[NAMES.len() - 1];
    }
    let last = LAST.with(std::cell::Cell::get);
    if free.len() > 1 && last < NAMES.len() {
        let previous = NAMES[last];
        free.retain(|n| *n != previous);
    }
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let chosen = free[(mix(seed) % free.len() as u64) as usize];
    if let Some(index) = NAMES.iter().position(|n| *n == chosen) {
        LAST.with(|last| last.set(index));
    }
    chosen
}

std::thread_local! {
    static LAST: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_capitalised_and_plentiful() {
        let mut all: Vec<&str> = NAMES.to_vec();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), NAMES.len(), "duplicate names");
        assert!(NAMES.len() >= 200, "the list has at least 200 names: {}", NAMES.len());
        assert!(NAMES.iter().all(|n| n.chars().next().is_some_and(char::is_uppercase) && !n.contains(' ') && n.chars().all(char::is_alphabetic)));
    }

    #[test]
    fn pick_avoids_used_names_and_changes_between_picks() {
        let mut used = std::collections::BTreeSet::new();
        used.insert("Orca".to_owned());
        used.insert("Dolphin".to_owned());
        let first = pick(&used);
        assert_ne!(first, "Orca");
        assert_ne!(first, "Dolphin");
        let second = pick(&used);
        assert_ne!(first, second);
        for _ in 0..20 {
            assert!(!used.contains(pick(&used)));
        }
    }

    #[test]
    fn pick_falls_back_to_one_word_when_every_name_is_taken() {
        let used: std::collections::BTreeSet<String> = NAMES.iter().map(|n| (*n).to_owned()).collect();
        assert_eq!(pick(&used), NAMES[NAMES.len() - 1]);
    }
}
