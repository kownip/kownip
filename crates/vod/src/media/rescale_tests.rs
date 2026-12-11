use super::*;

#[test]
fn writer_chain_composition() {
    // Encryption composes by replacing the tail around any muxer
    // (CONTEXT.md §3 Stage 5): the head must survive that.
    use std::cell::RefCell;
    use std::rc::Rc;
    let got: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let g1 = got.clone();
    let g2 = got.clone();
    let head = move |p: &[u8]| {
        g1.borrow_mut().extend_from_slice(p);
        Ok(())
    };
    // stand-in for aes_cbc_encrypt_write
    let enc = move |p: &[u8]| {
        let x: Vec<u8> = p.iter().map(|b| b ^ 0xFF).collect();
        g2.borrow_mut().extend_from_slice(&x);
        Ok(())
    };
    let mut encrypted = SegmentWriter {
        write_head: Some(Box::new(head)),
        write_tail: Some(Box::new(enc)),
    };
    encrypted.write(&[0x00]).unwrap();
    let got = got.borrow();
    assert!(
        got.len() == 1 && got[0] == 0xFF,
        "tail wrapper must transform the byte: got {:#x?}",
        *got
    );
}

#[test]
fn rescale_products_over_64_bits() {
    // 60 h at 1 GHz to 90 kHz.
    let hours = 60 * 3600;
    assert_eq!(
        rescale_time(hours * 1_000_000_000, 1_000_000_000, 90_000),
        hours * 90_000
    );
    assert_eq!(
        ticks_to_milliseconds(u32::MAX as u64 * 4_000_000, u32::MAX),
        4_000_000_000
    );
    // The end of an unbounded range stays unbounded.
    assert_eq!(milliseconds_to_ticks(u64::MAX, 90_000), u64::MAX);
    assert_eq!(rescale_time_neg(i64::MIN, 1, 1000), -i64::MAX);
    assert_eq!(
        bitrate(200 << 30, 36_000_000_000_000, 1_000_000_000),
        47721858
    );
}

#[test]
fn timeline_bound() {
    assert!(!timeline_exceeded(u32::MAX as u64, 1000));
    assert!(timeline_exceeded(u32::MAX as u64 + 1, 1000));
    assert!(!timeline_exceeded(0, 0));
    assert!(timeline_exceeded(u64::MAX, u32::MAX));
}
