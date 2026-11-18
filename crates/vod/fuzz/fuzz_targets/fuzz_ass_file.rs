#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(error) = vod_fuzz::check("FuzzBuildASSFile", data) {
        panic!("{error}");
    }
});
