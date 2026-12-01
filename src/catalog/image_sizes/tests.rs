use super::*;

/// A JPEG of `width` x `height` with a gradient, so it is not trivially
/// compressible.
pub(crate) fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
    });
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(&image)
        .expect("encode jpeg");
    bytes
}

/// A PNG with an alpha channel, half transparent.
pub(crate) fn png_with_alpha(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, _| {
        image::Rgba([200, 30, 30, if x < width / 2 { 0 } else { 255 }])
    });
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("encode png");
    bytes
}

fn write(data_dir: &Path, rel: &str, bytes: &[u8]) -> Stamp {
    let path = data_dir.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, bytes).expect("write");
    Stamp::of(&std::fs::metadata(&path).expect("metadata"))
}

fn dimensions(bytes: &[u8]) -> (u32, u32) {
    let image = image::load_from_memory(bytes).expect("decode");
    (image.width(), image.height())
}

#[test]
fn width_snaps_up_to_the_next_allowed_width() {
    let cases: [(&str, Option<u32>); 9] = [
        ("1", Some(320)),
        ("320", Some(320)),
        ("321", Some(640)),
        ("700", Some(960)),
        ("1280", Some(1280)),
        ("1920", Some(1920)),
        ("1921", None),
        ("5000", None),
        ("99999999999999999999999", None),
    ];
    for (raw, want) in cases {
        assert_eq!(requested_width(Some(raw)).expect(raw), want, "w={raw}");
    }
    assert_eq!(requested_width(None).expect("absent"), None);
}

#[test]
fn bad_width_is_invalid_width() {
    for raw in ["", "0", "-5", "abc", "12px", "1.5", " 3"] {
        let failure = requested_width(Some(raw)).expect_err(raw);
        let response = api::write_error(failure);
        assert_eq!(response.status(), 400, "w={raw:?}");
    }
}

#[tokio::test]
async fn resize_keeps_the_aspect_ratio() {
    let dir = tempfile::tempdir().expect("tempdir");
    let stamp = write(dir.path(), "images/a/backdrop.jpg", &jpeg(1000, 500));
    let made = variant(dir.path(), "images/a/backdrop.jpg", stamp, 320)
        .await
        .expect("variant")
        .expect("resized");
    assert_eq!(made.content_type, "image/jpeg");
    assert_eq!(dimensions(&made.bytes), (320, 160));

    let stamp = write(dir.path(), "images/b/poster.jpg", &jpeg(500, 750));
    let made = variant(dir.path(), "images/b/poster.jpg", stamp, 320)
        .await
        .expect("variant")
        .expect("resized");
    assert_eq!(dimensions(&made.bytes), (320, 480));
}

#[tokio::test]
async fn no_upscale() {
    let dir = tempfile::tempdir().expect("tempdir");
    let stamp = write(dir.path(), "images/a/poster.jpg", &jpeg(300, 450));
    for width in [320, 1920] {
        let made = variant(dir.path(), "images/a/poster.jpg", stamp, width)
            .await
            .expect("variant");
        assert!(made.is_none(), "width {width}");
    }
    // Same width as the source is not a resize either.
    let stamp = write(dir.path(), "images/b/poster.jpg", &jpeg(640, 960));
    assert!(variant(dir.path(), "images/b/poster.jpg", stamp, 640)
        .await
        .expect("variant")
        .is_none());
    assert!(!dir
        .path()
        .join(CACHE_DIR)
        .join("images/a/poster.jpg")
        .exists());
}

#[tokio::test]
async fn alpha_stays_png_with_alpha() {
    let dir = tempfile::tempdir().expect("tempdir");
    let stamp = write(dir.path(), "images/a/logo.png", &png_with_alpha(800, 200));
    let made = variant(dir.path(), "images/a/logo.png", stamp, 320)
        .await
        .expect("variant")
        .expect("resized");
    assert_eq!(made.content_type, "image/png");
    let image =
        image::load_from_memory_with_format(&made.bytes, image::ImageFormat::Png).expect("png");
    assert!(image.color().has_alpha());
    assert_eq!((image.width(), image.height()), (320, 80));
    let rgba = image.to_rgba8();
    assert_eq!(rgba.get_pixel(0, 40)[3], 0, "left half stays transparent");
    assert_eq!(rgba.get_pixel(319, 40)[3], 255);
}

#[tokio::test]
async fn cached_copy_is_reused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rel = "images/a/backdrop.jpg";
    let stamp = write(dir.path(), rel, &jpeg(1000, 500));
    let cache = dir.path().join(CACHE_DIR).join(rel);
    let first = variant(dir.path(), rel, stamp, 640)
        .await
        .expect("variant")
        .expect("resized");
    let second = variant(dir.path(), rel, stamp, 640)
        .await
        .expect("variant")
        .expect("resized");
    assert_eq!(first.bytes, second.bytes);
    assert_eq!(encodes(&cache), 1);
    let names: Vec<String> = std::fs::read_dir(&cache)
        .expect("cache dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec![format!("w640-{}-{}.jpg", stamp.modified_ms, stamp.len)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_make_one_copy() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rel = "images/a/backdrop.jpg";
    let stamp = write(dir.path(), rel, &jpeg(1600, 900));
    let data_dir = dir.path().to_path_buf();
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let data_dir = data_dir.clone();
            tokio::spawn(async move { variant(&data_dir, rel, stamp, 960).await })
        })
        .collect();
    let mut outputs = Vec::new();
    for task in tasks {
        outputs.push(
            task.await
                .expect("join")
                .expect("variant")
                .expect("resized"),
        );
    }
    assert!(outputs.iter().all(|o| o.bytes == outputs[0].bytes));
    let cache = data_dir.join(CACHE_DIR).join(rel);
    assert_eq!(encodes(&cache), 1);
    assert_eq!(std::fs::read_dir(&cache).expect("cache dir").count(), 1);
    assert!(locks()
        .lock()
        .expect("locks")
        .keys()
        .all(|key| !key.starts_with(&cache)));
}

#[tokio::test]
async fn a_replaced_source_gets_a_new_copy() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rel = "images/a/backdrop.jpg";
    let old = write(dir.path(), rel, &jpeg(1000, 500));
    let first = variant(dir.path(), rel, old, 320)
        .await
        .expect("variant")
        .expect("resized");
    assert_eq!(dimensions(&first.bytes), (320, 160));

    // A refresh writes other artwork over the same path.
    let new = write(dir.path(), rel, &jpeg(1000, 1000));
    assert_ne!(old, new);
    let second = variant(dir.path(), rel, new, 320)
        .await
        .expect("variant")
        .expect("resized");
    assert_eq!(dimensions(&second.bytes), (320, 320));
    // The old copy is gone.
    let cache = dir.path().join(CACHE_DIR).join(rel);
    assert_eq!(std::fs::read_dir(&cache).expect("cache dir").count(), 1);
}

#[tokio::test]
async fn remove_variants_deletes_the_copies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rel = "images/a/backdrop.jpg";
    let stamp = write(dir.path(), rel, &jpeg(1000, 500));
    for width in [320, 640] {
        variant(dir.path(), rel, stamp, width)
            .await
            .expect("variant")
            .expect("resized");
    }
    let data_dir = dir.path().to_string_lossy().into_owned();
    // A path that is not local is ignored.
    remove_variants(&data_dir, "../images/a/backdrop.jpg");
    remove_variants(&data_dir, "");
    assert!(dir.path().join(CACHE_DIR).join(rel).exists());
    remove_variants(&data_dir, rel);
    assert!(!dir.path().join(CACHE_DIR).join(rel).exists());
    assert!(dir.path().join(rel).exists(), "the source is not touched");
    // Removing again is fine.
    remove_variants(&data_dir, rel);
}

#[tokio::test]
async fn undecodable_source_serves_the_original() {
    let dir = tempfile::tempdir().expect("tempdir");
    let stamp = write(dir.path(), "images/a/poster.jpg", b"not an image");
    assert!(variant(dir.path(), "images/a/poster.jpg", stamp, 320)
        .await
        .expect("variant")
        .is_none());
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
