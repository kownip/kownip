//! Archive parsers on fixture archives, and members read through a fake server.

mod encrypted;
mod member;
mod rar;
mod sevenzip;

pub(super) fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/src/usenet/archive/testdata/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture exists")
}
