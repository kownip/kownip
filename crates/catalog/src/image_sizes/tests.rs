use super::testing::jpeg;
use super::*;

fn write(data_dir: &Path, rel: &str, bytes: &[u8]) -> Stamp {
    let path = data_dir.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, bytes).expect("write");
    Stamp::of(&std::fs::metadata(&path).expect("metadata"))
}

/// Not a check: prints the time to make a 1280 copy of a 3840x2160 JPEG.
/// `cargo test --release resize_timing -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn resize_timing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rel = "images/a/backdrop.jpg";
    let stamp = write(dir.path(), rel, &jpeg(3840, 2160));
    for width in [320, 1280, 1920] {
        let start = std::time::Instant::now();
        let made = variant(dir.path(), rel, stamp, width)
            .await
            .expect("variant")
            .expect("resized");
        println!(
            "w={width}: {:?}, {} bytes",
            start.elapsed(),
            made.bytes.len()
        );
    }
}
