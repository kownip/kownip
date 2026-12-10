//! Room names: a generator for the default name and the rule for custom ones.

/// Neutral adjectives for generated names.
const ADJECTIVES: [&str; 48] = [
    "Amber", "Breezy", "Bright", "Calm", "Cosy", "Crisp", "Dusty", "Eager", "Gentle", "Golden",
    "Hazy", "Humble", "Jolly", "Keen", "Lively", "Lucky", "Mellow", "Merry", "Misty", "Modest",
    "Nimble", "Quiet", "Rapid", "Rosy", "Rustic", "Silver", "Smooth", "Snowy", "Sunny", "Swift",
    "Tidy", "Velvet", "Warm", "Wild", "Windy", "Witty", "Zesty", "Coral", "Ivory", "Maple",
    "Olive", "Pearl", "Plain", "Proud", "Sandy", "Steady", "Tawny", "Willow",
];

/// Neutral nouns for generated names.
const NOUNS: [&str; 48] = [
    "Acorn", "Anchor", "Badger", "Beacon", "Bridge", "Canyon", "Cedar", "Comet", "Dune", "Falcon",
    "Fern", "Garden", "Harbor", "Heron", "Island", "Lantern", "Lagoon", "Meadow", "Mesa", "Otter",
    "Orchard", "Pebble", "Pine", "Pond", "Prairie", "Quartz", "Raven", "Ridge", "River", "Sparrow",
    "Summit", "Thicket", "Tulip", "Valley", "Violet", "Walnut", "Wharf", "Willow", "Aspen",
    "Basin", "Birch", "Brook", "Cove", "Delta", "Ember", "Grove", "Marsh", "Spruce",
];

/// "Adjective Noun", not taken. `existing` returns true for a taken name;
/// `pick(n)` returns a number in `0..n`. After 100 tries it appends " 2",
/// " 3" and so on to the last pair.
pub fn generate(existing: &dyn Fn(&str) -> bool, pick: &mut dyn FnMut(usize) -> usize) -> String {
    let mut name = String::new();
    for _ in 0..100 {
        let adjective = ADJECTIVES[pick(ADJECTIVES.len()) % ADJECTIVES.len()];
        let noun = NOUNS[pick(NOUNS.len()) % NOUNS.len()];
        name = format!("{adjective} {noun}");
        if !existing(&name) {
            return name;
        }
    }
    (2..)
        .map(|n| format!("{name} {n}"))
        .find(|candidate| !existing(candidate))
        .unwrap_or(name)
}

/// A custom room name: trimmed, 1 to 40 characters, no control characters.
pub fn validate(name: &str) -> Result<String, &'static str> {
    let name = name.trim();
    let len = name.chars().count();
    if len == 0 {
        return Err("empty");
    }
    if len > 40 {
        return Err("too_long");
    }
    if name.chars().any(char::is_control) {
        return Err("control_characters");
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_is_deterministic_for_a_fixed_pick() {
        let mut pick = |_| 0;
        assert_eq!(generate(&|_| false, &mut pick), "Amber Acorn");
    }

    #[test]
    fn generate_avoids_taken_names() {
        let mut next = 0;
        let mut pick = |_| {
            next += 1;
            // Pairs (0, 0) then (1, 1).
            (next - 1) / 2
        };
        let name = generate(&|n| n == "Amber Acorn", &mut pick);
        assert_eq!(name, "Breezy Anchor");
    }

    #[test]
    fn generate_appends_a_number_after_100_tries() {
        let mut pick = |_| 0;
        let name = generate(&|n| n == "Amber Acorn" || n == "Amber Acorn 2", &mut pick);
        assert_eq!(name, "Amber Acorn 3");
    }

    #[test]
    fn the_word_lists_are_large_enough() {
        assert!(ADJECTIVES.len() >= 40 && NOUNS.len() >= 40);
    }

    #[test]
    fn validate_trims_and_checks_length_and_characters() {
        assert_eq!(validate("  Movie night "), Ok("Movie night".to_string()));
        assert!(validate("").is_err());
        assert!(validate("   ").is_err());
        assert!(validate(&"x".repeat(41)).is_err());
        assert!(validate(&"x".repeat(40)).is_ok());
        assert!(validate("\u{7}").is_err());
        assert!(validate("a\u{7}b").is_err());
    }
}
