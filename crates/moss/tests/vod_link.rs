//! Proves the workspace builds and links with vod's `rusqlite` beside moss's
//! `sqlx`: only one crate may link `sqlite3`, and both must resolve to the same
//! `libsqlite3-sys` (handoff decision O1).

#[test]
fn vod_is_linked() {
    let name = std::any::type_name::<vod::api::Capabilities>();
    assert!(name.contains("Capabilities"), "{name}");
}
