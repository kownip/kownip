//! The forms ids take on the way in and out.
//!
//! Items, libraries and seasons keep moss's UUID with dashes: the apps key
//! the libraries they store by it. A media source id is the file id without
//! dashes, because Infuse cuts a dashed `MediaSourceId` at its first dash.
//! User ids are moss's 32 hex characters already. Every id the layer reads
//! may come in either form, in any case.

/// The moss form of a catalog id the app sent: lower case, with the dashes
/// of a UUID put back when it came as 32 hex characters.
pub fn catalog(given: &str) -> String {
    let given = given.trim().to_ascii_lowercase();
    if given.len() == 32 && given.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!(
            "{}-{}-{}-{}-{}",
            &given[..8],
            &given[8..12],
            &given[12..16],
            &given[16..20],
            &given[20..]
        )
    } else {
        given
    }
}

/// The id of the media source of the file `file_id`.
pub fn media_source(file_id: &str) -> String {
    crate::dto::dashless(file_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_come_back_dashed() {
        let dashed = "0a1b2c3d-4e5f-4a6b-8c7d-8e9fa0b1c2d3";
        assert_eq!(catalog(dashed), dashed);
        assert_eq!(catalog("0A1B2C3D4E5F4A6B8C7D8E9FA0B1C2D3"), dashed);
        assert_eq!(catalog(&dashed.to_uppercase()), dashed);
        assert_eq!(media_source(dashed), "0a1b2c3d4e5f4a6b8c7d8e9fa0b1c2d3");
        // Not a UUID: kept as it is, in lower case.
        assert_eq!(catalog("img-1"), "img-1");
    }
}
