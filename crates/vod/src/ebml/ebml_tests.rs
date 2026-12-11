use super::*;
use std::cell::{Cell, RefCell};

// FuzzEBML seeds, run as plain tests: any input must parse or fail with
// ErrBadData — a panic, a hang, or any other error class fails the run.
fn fuzz_one(data: &[u8]) {
    let n = Cell::new(0usize);
    let nr = &n;
    let mut specs = vec![
        Spec::uint(0x2AD7B1, |v| nr.set(nr.get().wrapping_add(v.uint as usize))),
        Spec::float(0x4489, |_| nr.set(nr.get() + 1)),
        Spec::string(0x86, |v| nr.set(nr.get() + v.str.len())),
        Spec::binary(0x63A2, |v| nr.set(nr.get() + v.str.len())),
        Spec::master(0xAE, vec![Spec::uint(0xD7, |_| nr.set(nr.get() + 1))]),
        Spec::custom(0xBB, |c, end| {
            nr.set(nr.get() + (end - c.pos));
            Ok(())
        }),
    ];
    let mut c = Cursor::over(data);
    if let Err(e) = c.parse_master(&mut specs) {
        assert!(e.is(&ERR_BAD_DATA), "undocumented error class: {e}");
    }
    let _ = RefCell::new(0);
}
