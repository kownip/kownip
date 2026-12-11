use crate::media::{self};
fn params() -> media::ParseParams {
    media::ParseParams {
        codecs_mask: u64::MAX,
        ..Default::default()
    }
}
fn corpus(name: &str) -> Vec<u8> {
    let root = std::env::var_os("VOD_TEST_CORPUS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/files")
        });
    std::fs::read(root.join(name)).unwrap()
}
