//! The EBML primitives the Matroska reader needs.
//!
//! Port of vod/mkv/ebml.c (383 lines) + ebml.h. The C threads an
//! ebml_context_t{cur_pos, end_pos} through a table of ebml_spec_t entries and
//! dispatches on element type; Rust keeps the same table-driven shape, but the
//! per-element destination is a closure (Set/Custom) instead of a struct
//! offset, since there is no offsetof assignment.

use crate::error::{Error, Result};

#[cfg(test)]
mod ebml_tests;
#[cfg(test)]
mod limits_tests;

sentinel!(
    /// The Rust spelling of VOD_BAD_DATA: the bytes are not valid EBML. Every
    /// parse failure in this package returns it (wrapped with the element id
    /// for context).
    pub ERR_BAD_DATA, "ebml: bad data"
);

/// Ports ebml_type_t (vod/mkv/ebml.h:13-21).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Type {
    /// Unknown element: skip by size.
    None,
    /// Big-endian accumulate (ebml.c:138).
    Uint,
    /// Byte-swapped, Matroska is big-endian (ebml.c:154).
    Float,
    /// Zero-copy view into the read buffer (ebml.c:259).
    String,
    /// Zero-copy view into the read buffer (ebml.c:260).
    Binary,
    /// Recurse into children (ebml.c:263).
    Master,
    /// Call a parser (ebml.c:278).
    Custom,
}

// MaxSizes ports ebml_max_sizes[] (vod/mkv/ebml.c:31-38): per-type size caps.
// Master is uncapped (0).
pub const MAX_UINT_SIZE: u64 = 8;
pub const MAX_FLOAT_SIZE: u64 = 8;
pub const MAX_STRING_SIZE: u64 = 0x1000000; // 16MB
pub const MAX_BINARY_SIZE: u64 = 0x10000000; // 256MB

/// One parsed scalar, handed to a Spec's `set` closure.
#[derive(Clone, Copy, Debug, Default)]
pub struct Value<'b> {
    pub uint: u64,
    pub float: f64,
    /// View into the parsed buffer; do not retain past it.
    pub str: &'b [u8],
}

/// Ports ebml_parser_t (vod/mkv/ebml.h:45). It runs with the cursor scoped to
/// the element payload ([pos, end)); whatever it does not consume is skipped by
/// the caller, exactly as the C resets *context = next_context after the
/// callback returns (ebml.c:291).
pub type CustomParser<'s, 'b> = Box<dyn FnMut(&mut Cursor<'b>, usize) -> Result<()> + 's>;
pub type SetFn<'s, 'b> = Box<dyn FnMut(Value<'b>) + 's>;

/// Ports one ebml_spec_t row (vod/mkv/ebml.h:30-35): the id, the type, and
/// where the value goes. `truncate` ports EBML_TRUNCATE_SIZE (ebml.h:10): an
/// over-long size is clamped to the enclosing scope instead of failing, which
/// is how Cluster/Block payloads survive short reads.
pub struct Spec<'s, 'b> {
    pub id: u32,
    pub typ: Type,
    pub set: Option<SetFn<'s, 'b>>,
    pub children: Vec<Spec<'s, 'b>>,
    pub custom: Option<CustomParser<'s, 'b>>,
    pub truncate: bool,
}

impl<'s, 'b> Spec<'s, 'b> {
    fn base(id: u32, typ: Type) -> Spec<'s, 'b> {
        Spec {
            id,
            typ,
            set: None,
            children: Vec::new(),
            custom: None,
            truncate: false,
        }
    }
    pub fn uint(id: u32, f: impl FnMut(Value<'b>) + 's) -> Self {
        Spec {
            set: Some(Box::new(f)),
            ..Self::base(id, Type::Uint)
        }
    }
    pub fn float(id: u32, f: impl FnMut(Value<'b>) + 's) -> Self {
        Spec {
            set: Some(Box::new(f)),
            ..Self::base(id, Type::Float)
        }
    }
    pub fn string(id: u32, f: impl FnMut(Value<'b>) + 's) -> Self {
        Spec {
            set: Some(Box::new(f)),
            ..Self::base(id, Type::String)
        }
    }
    pub fn binary(id: u32, f: impl FnMut(Value<'b>) + 's) -> Self {
        Spec {
            set: Some(Box::new(f)),
            ..Self::base(id, Type::Binary)
        }
    }
    /// A row with a type but no destination (value is parsed and dropped).
    pub fn typed(id: u32, typ: Type) -> Self {
        Self::base(id, typ)
    }
    pub fn master(id: u32, children: Vec<Spec<'s, 'b>>) -> Self {
        Spec {
            children,
            ..Self::base(id, Type::Master)
        }
    }
    pub fn custom(id: u32, f: impl FnMut(&mut Cursor<'b>, usize) -> Result<()> + 's) -> Self {
        Spec {
            custom: Some(Box::new(f)),
            ..Self::base(id, Type::Custom)
        }
    }
    pub fn truncated(mut self) -> Self {
        self.truncate = true;
        self
    }
}

/// Ports ebml_context_t (vod/mkv/ebml.h:23-28): a position in a buffer. `end`
/// bounds the enclosing scope; unknown-size elements consume the rest of it
/// (ebml.c:100-135).
#[derive(Clone, Debug)]
pub struct Cursor<'b> {
    pub buf: &'b [u8],
    pub pos: usize,
    pub end: usize,
}

impl<'b> Cursor<'b> {
    /// Scopes a cursor to buf[off:off+length].
    pub fn new(buf: &'b [u8], off: usize, length: usize) -> Cursor<'b> {
        Cursor {
            buf,
            pos: off,
            end: off + length,
        }
    }

    /// `&Cursor{Buf: buf, Pos: 0, End: len(buf)}`.
    pub fn over(buf: &'b [u8]) -> Cursor<'b> {
        Cursor {
            buf,
            pos: 0,
            end: buf.len(),
        }
    }

    /// The bytes left in the scope.
    pub fn remaining(&self) -> isize {
        self.end as isize - self.pos as isize
    }

    /// Ports ebml_read_num (vod/mkv/ebml.c:55-97): a variable-length integer
    /// whose first byte's MSB position sets the total length (1..8 bytes). IDs
    /// keep the marker bit (remove_first_bit=false); sizes strip it. It returns
    /// the value and the byte length of the encoding.
    pub fn read_num(&mut self, max_size: usize, remove_first_bit: bool) -> Result<(u64, usize)> {
        if self.pos >= self.end {
            return Err(wrap_err(0, "ebml_read_num: stream overflow (1)"));
        }
        let first = self.buf[self.pos];
        self.pos += 1;
        let num_size = 8 - floor_log2_first(first);
        if num_size > max_size {
            return Err(wrap_err(
                0,
                "ebml_read_num: number size greater than the limit",
            ));
        }
        if num_size - 1 > self.end - self.pos {
            return Err(wrap_err(0, "ebml_read_num: stream overflow (2)"));
        }
        let mut value: u64 = if remove_first_bit {
            first as u64 & !(1u64 << floor_log2_first(first))
        } else {
            first as u64
        };
        for _ in 0..num_size - 1 {
            value = (value << 8) | self.buf[self.pos] as u64;
            self.pos += 1;
        }
        Ok((value, num_size))
    }

    /// Ports ebml_read_id (vod/mkv/ebml.h:7): a VInt of at most 4 bytes with
    /// the marker bit kept.
    pub fn read_id(&mut self) -> Result<(u32, usize)> {
        let (v, n) = self.read_num(4, false)?;
        Ok((v as u32, n))
    }

    /// Ports ebml_read_size (vod/mkv/ebml.c:100-135). An unknown (all-1s) size
    /// consumes the rest of the enclosing scope; otherwise the size must fit in
    /// the scope unless truncate is set, in which case it is clamped.
    pub fn read_size(&mut self, truncate: bool) -> Result<u64> {
        let (size, num_bytes) = self.read_num(8, true)?;
        let left = (self.end as i64 - self.pos as i64) as u64;
        if is_unknown_size(size, num_bytes) {
            return Ok(left);
        }
        if size <= left {
            return Ok(size);
        }
        if truncate {
            return Ok(left);
        }
        Err(wrap_err(
            0,
            "ebml_read_size: size greater than the remaining stream bytes",
        ))
    }

    /// Ports ebml_read_uint (vod/mkv/ebml.c:138-151): big-endian accumulation
    /// of size bytes. Like the C (which reads through a local src copy), it
    /// does NOT advance the cursor; parse_element performs the single trailing
    /// advance for all scalar types.
    pub(crate) fn read_uint(&self, size: u64) -> Result<u64> {
        if ((self.end as i64 - self.pos as i64) as u64) < size {
            return Err(wrap_err(0, "ebml_read_uint: stream overflow"));
        }
        let mut value: u64 = 0;
        for i in 0..size as usize {
            value = (value << 8) | self.buf[self.pos + i] as u64;
        }
        Ok(value)
    }

    /// Ports ebml_read_float (vod/mkv/ebml.c:154-196). Size 0 yields 0; size
    /// 4/8 is big-endian wire order converted to host float. Like read_uint it
    /// peeks; the caller advances.
    pub(crate) fn read_float(&self, size: u64) -> Result<f64> {
        match size {
            0 => Ok(0.0),
            4 => {
                if self.end as i64 - (self.pos as i64) < 4 {
                    return Err(wrap_err(0, "ebml_read_float: stream overflow"));
                }
                let v = u32::from_be_bytes(self.buf[self.pos..self.pos + 4].try_into().unwrap());
                Ok(f32::from_bits(v) as f64)
            }
            8 => {
                if self.end as i64 - (self.pos as i64) < 8 {
                    return Err(wrap_err(0, "ebml_read_float: stream overflow"));
                }
                let v = u64::from_be_bytes(self.buf[self.pos..self.pos + 8].try_into().unwrap());
                Ok(f64::from_bits(v))
            }
            _ => Err(wrap_err(0, "ebml_read_float: invalid float size")),
        }
    }

    /// Ports ebml_parse_element (vod/mkv/ebml.c:199-301): read the size, then
    /// dispatch on the spec type. `spec == None` (or Type::None) means an
    /// unknown element id, which is skipped safely by size.
    pub fn parse_element(&mut self, spec: Option<&mut Spec<'_, 'b>>) -> Result<()> {
        let (id, typ, truncate) = match &spec {
            Some(s) => (s.id, s.typ, s.truncate),
            None => (0, Type::None, false),
        };
        let size = self.read_size(truncate)?;
        if typ == Type::None {
            if ((self.end as i64 - self.pos as i64) as u64) < size {
                return Err(wrap_err(id, "ebml_parse_element: skip overflows scope"));
            }
            self.pos += size as usize;
            return Ok(());
        }
        let spec = spec.unwrap();
        let max_size: u64 = match typ {
            Type::Uint => MAX_UINT_SIZE,
            Type::Float => MAX_FLOAT_SIZE,
            Type::String => MAX_STRING_SIZE,
            Type::Binary => MAX_BINARY_SIZE,
            _ => 0,
        };
        if max_size != 0 && size > max_size {
            return Err(wrap_err(id, "ebml_parse_element: invalid size for element"));
        }
        match typ {
            Type::Uint => {
                let v = self.read_uint(size)?;
                if let Some(set) = spec.set.as_mut() {
                    set(Value {
                        uint: v,
                        float: 0.0,
                        str: &[],
                    });
                }
            }
            Type::Float => {
                let v = self.read_float(size)?;
                if let Some(set) = spec.set.as_mut() {
                    set(Value {
                        uint: 0,
                        float: v,
                        str: &[],
                    });
                }
            }
            Type::String | Type::Binary => {
                if ((self.end as i64 - self.pos as i64) as u64) < size {
                    return Err(wrap_err(
                        id,
                        "ebml_parse_element: string/binary overflows scope",
                    ));
                }
                if let Some(set) = spec.set.as_mut() {
                    set(Value {
                        uint: 0,
                        float: 0.0,
                        str: &self.buf[self.pos..self.pos + size as usize],
                    });
                }
            }
            Type::Master => {
                let sub_end = self.pos + size as usize;
                if sub_end > self.end {
                    return Err(wrap_err(id, "ebml_parse_element: master overflows scope"));
                }
                let outer = self.end;
                self.end = sub_end;
                let r = self.parse_master(&mut spec.children);
                self.end = outer;
                self.pos = sub_end;
                return r;
            }
            Type::Custom => {
                let sub_end = self.pos + size as usize;
                if sub_end > self.end {
                    return Err(wrap_err(id, "ebml_parse_element: custom overflows scope"));
                }
                let outer = self.end;
                self.end = sub_end;
                let r = match spec.custom.as_mut() {
                    Some(f) => f(self, sub_end),
                    None => Ok(()),
                };
                self.end = outer;
                self.pos = sub_end;
                return r;
            }
            Type::None => unreachable!(),
        }
        self.pos += size as usize;
        Ok(())
    }

    /// Ports ebml_parse_single (vod/mkv/ebml.c:304-335): read one id, find its
    /// spec row, dispatch. An id with no row is skipped by size, which is how
    /// forward-compatible elements (Void, CRC-32, unknown) are ignored.
    pub fn parse_single(&mut self, specs: &mut [Spec<'_, 'b>]) -> Result<()> {
        let (id, _) = self.read_id()?;
        for s in specs.iter_mut() {
            if s.id == id {
                return self.parse_element(Some(s));
            }
        }
        self.parse_element(None)
    }

    /// Ports ebml_parse_master (vod/mkv/ebml.c:338-354): walk every child of a
    /// MASTER scope via its spec table.
    pub fn parse_master(&mut self, specs: &mut [Spec<'_, 'b>]) -> Result<()> {
        while self.pos < self.end {
            self.parse_single(specs)?;
        }
        Ok(())
    }

    /// Ports ebml_parse_header (vod/mkv/ebml.c:357-383): parse the lone EBML
    /// header element and validate its version/size bounds.
    pub fn parse_header(&mut self) -> Result<Header<'b>> {
        let mut h = Header::default();
        {
            let hr = std::cell::RefCell::new(&mut h);
            let mut syntax = vec![Spec::master(
                0x1A45DFA3,
                vec![
                    Spec::uint(0x42F7, |v| hr.borrow_mut().version = v.uint),
                    Spec::uint(0x42F3, |v| hr.borrow_mut().max_size = v.uint),
                    Spec::uint(0x42F2, |v| hr.borrow_mut().id_length = v.uint),
                    Spec::string(0x4282, |v| hr.borrow_mut().doc_type = v.str),
                    Spec::uint(0x4285, |v| hr.borrow_mut().doc_type_version = v.uint),
                ],
            )];
            self.parse_single(&mut syntax)?;
        }
        // port of the ebml_parse_header bounds check (ebml.c:371-380)
        if h.version > 1 || h.max_size > 8 || h.id_length > 4 || h.doc_type_version > 3 {
            return Err(wrap_err(
                0x1A45DFA3,
                "ebml_parse_header: unsupported header",
            ));
        }
        Ok(h)
    }
}

/// Ports the log2_byte macro (vod/mkv/ebml.c:4): position of the highest set
/// bit, with log2(0) defined as 0 (table row 0 yields 0x10 & 0xf).
fn floor_log2_first(b: u8) -> usize {
    if b == 0 {
        return 0;
    }
    let mut n = 0;
    let mut v = b;
    while v > 1 {
        n += 1;
        v >>= 1;
    }
    n
}

/// Ports is_unknown_size (vod/mkv/ebml.h:8): the value is all one-bits for its
/// encoded length.
pub fn is_unknown_size(num: u64, num_bytes: usize) -> bool {
    num.wrapping_add(1) == 1u64.wrapping_shl(7 * num_bytes as u32)
}

/// Ports ebml_header_t (vod/mkv/ebml.h:37-43).
#[derive(Clone, Debug, Default)]
pub struct Header<'b> {
    pub version: u64,
    pub max_size: u64,
    pub id_length: u64,
    pub doc_type: &'b [u8],
    pub doc_type_version: u64,
}

/// One element's id and size, read without its payload. The B1 extras walk
/// top-level Segment children with it, so a multi-megabyte attachment is
/// skipped by size and its bytes are never read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ElementHeader {
    pub id: u32,
    /// Payload bytes; meaningless when `unknown`.
    pub size: u64,
    /// All-ones size: the payload runs to the enclosing scope end.
    pub unknown: bool,
    /// Bytes of id plus size.
    pub len: usize,
}

/// Parses the id and size at the start of buf. buf needs only the header bytes
/// (at most 12), not the payload.
pub fn read_element_header(buf: &[u8]) -> Result<ElementHeader> {
    let mut c = Cursor::over(buf);
    let (id, _) = c.read_id()?;
    let (size, n) = c.read_num(8, true)?;
    Ok(ElementHeader {
        id,
        size,
        unknown: is_unknown_size(size, n),
        len: c.pos,
    })
}

fn wrap_err(_id: u32, msg: &str) -> Error {
    Error::wrap(format!("ebml: bad data: {msg}"), &ERR_BAD_DATA)
}
