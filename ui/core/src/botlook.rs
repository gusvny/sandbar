use std::collections::{BTreeMap, BTreeSet};

pub const COLOURS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mark {
    Diamond,
    Circle,
    Square,
    Triangle,
    Hexagon,
    Cross,
    Ring,
    Star,
}

impl Mark {
    pub const ALL: [Mark; 8] = [Mark::Diamond, Mark::Circle, Mark::Square, Mark::Triangle, Mark::Hexagon, Mark::Cross, Mark::Ring, Mark::Star];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }

    pub fn name(self) -> &'static str {
        match self {
            Mark::Diamond => "diamond",
            Mark::Circle => "circle",
            Mark::Square => "square",
            Mark::Triangle => "triangle",
            Mark::Hexagon => "hexagon",
            Mark::Cross => "cross",
            Mark::Ring => "ring",
            Mark::Star => "star",
        }
    }

    pub fn outline(self) -> &'static [(f32, f32)] {
        match self {
            Mark::Diamond => &DIAMOND,
            Mark::Circle => &ROUND,
            Mark::Square => &SQUARE,
            Mark::Triangle => &TRIANGLE,
            Mark::Hexagon => &HEXAGON,
            Mark::Cross => &CROSS,
            Mark::Ring => &RING,
            Mark::Star => &STAR,
        }
    }

    pub fn hollow(self) -> bool {
        self == Mark::Ring
    }
}

const DIAMOND: [(f32, f32); 4] = [(0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)];
const ROUND: [(f32, f32); 16] = [
    (0.5, 0.0), (0.3087, 0.0381), (0.1464, 0.1464), (0.0381, 0.3087), (0.0, 0.5), (0.0381, 0.6913), (0.1464, 0.8536), (0.3087, 0.9619),
    (0.5, 1.0), (0.6913, 0.9619), (0.8536, 0.8536), (0.9619, 0.6913), (1.0, 0.5), (0.9619, 0.3087), (0.8536, 0.1464), (0.6913, 0.0381),
];
const SQUARE: [(f32, f32); 4] = [(0.04, 0.04), (0.96, 0.04), (0.96, 0.96), (0.04, 0.96)];
const TRIANGLE: [(f32, f32); 3] = [(0.5, 0.0), (0.98, 0.96), (0.02, 0.96)];
const HEXAGON: [(f32, f32); 6] = [(0.5, 0.0), (0.067, 0.25), (0.067, 0.75), (0.5, 1.0), (0.933, 0.75), (0.933, 0.25)];
const CROSS: [(f32, f32); 12] = [(0.3333, 0.0), (0.6667, 0.0), (0.6667, 0.3333), (1.0, 0.3333), (1.0, 0.6667), (0.6667, 0.6667), (0.6667, 1.0), (0.3333, 1.0), (0.3333, 0.6667), (0.0, 0.6667), (0.0, 0.3333), (0.3333, 0.3333)];
const RING: [(f32, f32); 16] = [
    (0.5, 0.1), (0.3469, 0.1304), (0.2172, 0.2172), (0.1304, 0.3469), (0.1, 0.5), (0.1304, 0.6531), (0.2172, 0.7828), (0.3469, 0.8696),
    (0.5, 0.9), (0.6531, 0.8696), (0.7828, 0.7828), (0.8696, 0.6531), (0.9, 0.5), (0.8696, 0.3469), (0.7828, 0.2172), (0.6531, 0.1304),
];
const STAR: [(f32, f32); 10] = [(0.5, 0.0), (0.3736, 0.3261), (0.0245, 0.3455), (0.2955, 0.5664), (0.2061, 0.9045), (0.5, 0.715), (0.7939, 0.9045), (0.7045, 0.5664), (0.9755, 0.3455), (0.6264, 0.3261)];

pub const MARK_COUNT: usize = Mark::ALL.len();

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Look {
    pub colour: usize,
    pub mark: Mark,
}

const SEED: u64 = 6_870_919;

pub fn of_name(name: &str) -> Look {
    let h = mix(hash(name.trim().as_bytes()) ^ SEED);
    Look { colour: (h % COLOURS as u64) as usize, mark: Mark::ALL[((h >> 32) % MARK_COUNT as u64) as usize] }
}

pub fn assign<'a>(names: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, Look> {
    let mut sorted: Vec<&str> = names.into_iter().map(str::trim).filter(|n| !n.is_empty()).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let own: Vec<Look> = sorted.iter().map(|n| of_name(n)).collect();
    let mut hashing_to: BTreeMap<Look, usize> = BTreeMap::new();
    for look in &own {
        *hashing_to.entry(*look).or_default() += 1;
    }
    let contested = |look: &Look| hashing_to[look] > 1;
    let mut taken: BTreeSet<Look> = BTreeSet::new();
    let mut looks = BTreeMap::new();
    for (name, look) in sorted.iter().zip(&own).filter(|(_, look)| !contested(look)) {
        taken.insert(*look);
        looks.insert((*name).to_owned(), *look);
    }
    for (name, look) in sorted.iter().zip(&own).filter(|(_, look)| contested(look)) {
        let look = if taken.insert(*look) { *look } else { pairs_from(*look).find(|look| !taken.contains(look)).unwrap_or(*look) };
        taken.insert(look);
        looks.insert((*name).to_owned(), look);
    }
    looks
}

fn pairs_from(own: Look) -> impl Iterator<Item = Look> {
    (0..COLOURS).flat_map(move |c| (0..MARK_COUNT).map(move |m| Look { colour: (own.colour + c) % COLOURS, mark: Mark::ALL[(own.mark.index() + m) % MARK_COUNT] }))
}

fn hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        h ^= u64::from(*byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::NAMES;

    fn distinct<T: Ord>(values: impl IntoIterator<Item = T>) -> usize {
        values.into_iter().collect::<BTreeSet<_>>().len()
    }

    fn a_project(start: usize, size: usize, stride: usize) -> Vec<&'static str> {
        (0..size).map(|i| NAMES[(start + i * stride) % NAMES.len()]).collect()
    }

    fn colliding_on(what: impl Fn(Look) -> usize) -> (&'static str, &'static str) {
        let mut seen: BTreeMap<usize, &str> = BTreeMap::new();
        for name in NAMES {
            let key = what(of_name(name));
            if let Some(first) = seen.get(&key) {
                return (first, name);
            }
            seen.insert(key, name);
        }
        panic!("no two of the names clash")
    }

    #[test]
    fn the_set_of_marks_is_closed_and_each_shape_is_its_own() {
        assert_eq!(MARK_COUNT, 8);
        assert_eq!(COLOURS, 8);
        for mark in Mark::ALL {
            assert_eq!(Mark::ALL[mark.index()], mark, "{} is found by its place", mark.name());
            assert!(!mark.name().is_empty());
            let outline = mark.outline();
            assert!(outline.len() >= 3, "{} has a shape", mark.name());
            assert!(outline.iter().all(|(x, y)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y)), "{} is drawn inside its own square", mark.name());
        }
        let shapes: BTreeSet<Vec<(u32, u32)>> = Mark::ALL.iter().map(|m| m.outline().iter().map(|(x, y)| (x.to_bits(), y.to_bits())).collect()).collect();
        assert_eq!(shapes.len(), MARK_COUNT, "no two marks are the same shape");
        let names: BTreeSet<&str> = Mark::ALL.iter().map(|m| m.name()).collect();
        assert_eq!(names.len(), MARK_COUNT, "no two marks share a name");
        assert_eq!(Mark::ALL.iter().filter(|m| m.hollow()).copied().collect::<Vec<_>>(), vec![Mark::Ring], "the ring alone is a line, not a filled shape");
    }

    #[test]
    fn a_name_keeps_its_look_however_it_is_asked_for() {
        for name in ["Otter", "Cod", "nightwatch", "drifter", "Heron-2", "日本語", "a"] {
            let once = of_name(name);
            assert!(once.colour < COLOURS);
            for _ in 0..3 {
                assert_eq!(of_name(name), once, "{name} always reads the same");
            }
            assert_eq!(of_name(&format!("  {name}  ")), once, "the name is read trimmed");
            assert_eq!(assign([name]).get(name), Some(&once), "a bot alone in a project keeps the look of its name");
        }
        let forward = assign(["Otter", "Cod"]);
        assert_eq!(forward, assign(["Cod", "Otter"]), "the order bots were seen in changes nothing");
        assert_eq!(forward, assign(["Otter", "Cod", "Otter"]), "a bot seen twice is one bot");
        assert_eq!(forward, assign([" Otter", "Cod "]), "the names are read trimmed");
        assert!(assign(["", "   "]).is_empty(), "an empty name is no bot");
        assert_ne!(of_name("otter"), of_name("Otter"), "a name is read as it is spelled: two spellings are two names");
    }

    #[test]
    fn the_names_spread_over_the_whole_palette_and_the_whole_set_of_marks() {
        let alone: Vec<Look> = NAMES.iter().map(|n| of_name(n)).collect();
        for colour in 0..COLOURS {
            let seen = alone.iter().filter(|l| l.colour == colour).count();
            assert!(seen >= NAMES.len() / (COLOURS * 4), "colour {colour} is used by {seen} names: the palette is spread, not pooled");
        }
        for mark in Mark::ALL {
            let seen = alone.iter().filter(|l| l.mark == mark).count();
            assert!(seen >= NAMES.len() / (MARK_COUNT * 4), "{} is used by {seen} names: the marks are spread, not pooled", mark.name());
        }
    }

    #[test]
    fn two_bots_of_a_project_differ_in_colour_and_in_mark() {
        let bots = ["Orca", "Otter", "nightwatch", "Cod", "quickdev-runner", "watcher", "Conch", "drifter"];
        let pair = [bots[2], bots[5]];
        let projects: [&[&str]; 4] = [&bots[1..4], &pair, &bots[..7], &bots];
        for names in projects {
            let looks = assign(names.iter().copied());
            assert_eq!(distinct(looks.values().map(|l| l.colour)), names.len(), "{names:?}: a colour each");
            assert_eq!(distinct(looks.values().map(|l| l.mark)), names.len(), "{names:?}: a mark each");
            assert!(looks.iter().all(|(name, look)| *look == of_name(name)), "{names:?}: each wears the pair its own name hashes to, so the seed keeps the project's bots apart");
        }
    }

    #[test]
    fn no_two_bots_of_a_project_share_a_pair_whatever_their_number_or_order() {
        for size in 1..=COLOURS * MARK_COUNT {
            for (start, stride) in [(0, 1), (5, 2), (9, 3), (13, 5), (77, 7), (1, 11)] {
                let names = a_project(start, size, stride);
                let looks = assign(names.iter().copied());
                assert_eq!(looks.len(), size, "{size} bots, {size} looks");
                assert_eq!(distinct(looks.values().map(|l| (*l,))), size, "{size} bots, {size} pairs: {looks:?}");
                let mut shuffled = names.clone();
                shuffled.reverse();
                assert_eq!(assign(shuffled.iter().copied()), looks, "the order changes nothing, at {size} bots");
            }
        }
        let everyone = assign(NAMES.iter().copied());
        assert_eq!(everyone.len(), NAMES.len(), "a project may hold more bots than the palette has pairs");
        assert_eq!(everyone, assign(NAMES.iter().rev().copied()), "…and they keep their looks whatever the order");
    }

    #[test]
    fn a_bot_keeps_the_pair_of_its_name_unless_another_bot_hashes_to_it() {
        let (first_name, second_name) = colliding_on(|l| l.colour);
        assert_ne!(of_name(first_name), of_name(second_name), "{first_name} and {second_name} share a colour and not a pair");
        let looks = assign([second_name, first_name]);
        assert_eq!(looks[first_name], of_name(first_name), "{first_name} shares a colour with {second_name} and keeps the look of its name");
        assert_eq!(looks[second_name], of_name(second_name), "…as does {second_name}");

        let (first_name, second_name) = colliding_on(|l| l.colour * MARK_COUNT + l.mark.index());
        let (kept, moved) = if first_name < second_name { (first_name, second_name) } else { (second_name, first_name) };
        let looks = assign([moved, kept]);
        assert_eq!(looks[kept], of_name(kept), "{kept} and {moved} hash to one pair: the name that sorts first keeps it");
        assert_ne!(looks[moved], looks[kept], "…and the other takes a pair of its own");
        assert_eq!(looks[moved].colour, of_name(moved).colour, "…in the colour of its name");
        assert_ne!(looks[moved].mark, looks[kept].mark, "…told apart by its mark");
    }

    #[test]
    fn a_bot_whose_pair_nobody_else_hashes_to_keeps_it_whoever_joins() {
        for (start, size, stride) in [(0, 5, 3), (3, 5, 3), (40, 5, 3), (101, 5, 3), (180, 5, 3), (0, 7, 11), (60, 8, 23), (12, 12, 17)] {
            let before = a_project(start, size, stride);
            let before_looks = assign(before.iter().copied());
            for newcomer in NAMES.iter().copied().filter(|n| !before.contains(n)) {
                let after_looks = assign(before.iter().copied().chain([newcomer]));
                for (name, look) in &before_looks {
                    let shared = before.iter().copied().chain([newcomer]).any(|other| other != name.as_str() && of_name(other) == of_name(name));
                    if !shared {
                        assert_eq!(after_looks.get(name), Some(look), "{name} hashes to a pair of its own and keeps its look when {newcomer} joins {before:?}");
                    }
                }
                let moved: Vec<&str> = before_looks.iter().filter(|(name, look)| after_looks[*name] != **look).map(|(name, _)| name.as_str()).collect();
                assert!(moved.iter().all(|name| before.iter().copied().chain([newcomer]).any(|other| other != *name && of_name(other) == of_name(name))), "{newcomer} joins {before:?}: only a bot that shares its pair with another, the newcomer included, moves, not {moved:?}");
                assert_eq!(distinct(after_looks.values().map(|l| *l)), size + 1, "{newcomer} gets a pair of its own");
            }
        }
    }
}
