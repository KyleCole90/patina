//! Ruby Marshal 4.8, limited to the values Canvas puts in its session cookie.
//!
//! Heap values sit behind `Rc` because Marshal preserves object identity: when
//! Ruby dumps the same object twice it writes a back-reference (`@`). Decoding
//! turns a back-reference into a clone of the same `Rc`, and encoding writes one
//! wherever an `Rc` repeats, so a value Ruby produced re-encodes to its bytes.
//! Anything outside the subset is an error; nothing is guessed.

use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    /// An integer in Ruby's Fixnum range, -2^62 to 2^62 - 1, which Ruby never links.
    Int(i64),
    /// An integer outside the Fixnum range. Ruby links these by identity.
    Bignum(Rc<i64>),
    Float(Rc<f64>),
    Str(Rc<RString>),
    Symbol(String),
    Array(Rc<Vec<Value>>),
    Hash(Rc<RHash>),
    Time(Rc<RTime>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RString {
    pub bytes: Vec<u8>,
    pub encoding: Encoding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    UsAscii,
    Binary,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RHash {
    pub entries: Vec<(Value, Value)>,
    pub default: Option<Value>,
}

/// A Ruby `Time` as Marshal stores it: the 8 bytes `Time#_dump` packs, plus
/// the ivars it attaches (`nano_num`, `nano_den`, `submicro`, `offset`, `zone`).
#[derive(Clone, Debug, PartialEq)]
pub struct RTime {
    pub packed: [u8; 8],
    pub ivars: Vec<(String, Value)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Truncated,
    TrailingBytes,
    Version(u8, u8),
    Unsupported(String),
    BadLink(usize),
    BadSymlink(usize),
    Malformed(&'static str),
}

const FIXNUM_MIN: i64 = -(1 << 62);
const FIXNUM_MAX: i64 = (1 << 62) - 1;
/// Ruby writes integers in this range as `i`, and the rest as `l` bignums.
const SMALL: std::ops::Range<i64> = -(1 << 30)..(1 << 30);

impl Value {
    pub fn int(n: i64) -> Value {
        if (FIXNUM_MIN..=FIXNUM_MAX).contains(&n) {
            Value::Int(n)
        } else {
            Value::Bignum(Rc::new(n))
        }
    }

    /// Ruby string literals are UTF-8; `Symbol#to_s` and `SecureRandom.hex` give US-ASCII.
    pub fn str(s: &str, encoding: Encoding) -> Value {
        Value::Str(Rc::new(RString {
            bytes: s.as_bytes().to_vec(),
            encoding,
        }))
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Bignum(n) => Some(**n),
            _ => None,
        }
    }
}

impl RTime {
    pub fn is_utc(&self) -> bool {
        self.p() & (1 << 30) != 0
    }

    /// Seconds since the Unix epoch and nanoseconds, as `Time#to_i` and `Time#nsec`.
    pub fn unix(&self) -> Result<(i64, u32), Error> {
        if self.ivars.iter().any(|(k, _)| k == "year") {
            return Err(Error::Unsupported("Time with an out-of-range year".into()));
        }
        let (p, s) = (
            self.p(),
            u32::from_le_bytes(self.packed[4..].try_into().unwrap()),
        );
        let year = 1900 + i64::from((p >> 14) & 0xffff);
        let (month, day, hour) = ((p >> 10) & 0xf, (p >> 5) & 0x1f, p & 0x1f);
        let (min, sec, usec) = ((s >> 26) & 0x3f, (s >> 20) & 0x3f, s & 0xfffff);
        let days = days_from_civil(year, month + 1, day);
        let secs = days * 86_400 + i64::from(hour * 3600 + min * 60 + sec);
        let nano = match (self.ivar("nano_num"), self.ivar("nano_den")) {
            (Some(n), Some(d)) => match (n.as_i64(), d.as_i64()) {
                (Some(n), Some(d)) if d > 0 && (0..1000 * d).contains(&n) => (n / d) as u32,
                _ => return Err(Error::Malformed("Time nano ivars")),
            },
            _ => 0,
        };
        Ok((secs, usec * 1000 + nano))
    }

    pub fn ivar(&self, name: &str) -> Option<&Value> {
        self.ivars.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    fn p(&self) -> u32 {
        u32::from_le_bytes(self.packed[..4].try_into().unwrap())
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn decode(bytes: &[u8]) -> Result<Value, Error> {
    let mut r = Reader {
        buf: bytes,
        pos: 0,
        symbols: Vec::new(),
        objects: Vec::new(),
    };
    let (major, minor) = (r.byte()?, r.byte()?);
    if (major, minor) != (4, 8) {
        return Err(Error::Version(major, minor));
    }
    let value = r.value()?;
    if r.pos != bytes.len() {
        return Err(Error::TrailingBytes);
    }
    Ok(value)
}

pub fn encode(value: &Value) -> Vec<u8> {
    let mut w = Writer {
        out: vec![4, 8],
        symbols: HashMap::new(),
        objects: HashMap::new(),
        count: 0,
    };
    w.value(value);
    w.out
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    symbols: Vec<String>,
    /// The object table, in Ruby's numbering. `None` while a container is still
    /// being read, so a cycle is reported instead of looping.
    objects: Vec<Option<Value>>,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, Error> {
        let b = *self.buf.get(self.pos).ok_or(Error::Truncated)?;
        self.pos += 1;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.buf.len())
            .ok_or(Error::Truncated)?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    /// Ruby's `r_long`.
    fn long(&mut self) -> Result<i64, Error> {
        let c = self.byte()? as i8;
        Ok(match c {
            0 => 0,
            5..=127 => i64::from(c) - 5,
            -128..=-5 => i64::from(c) + 5,
            1..=4 => {
                let mut x = 0i64;
                for i in 0..c {
                    x |= i64::from(self.byte()?) << (8 * i);
                }
                x
            }
            _ => {
                let mut x = -1i64;
                for i in 0..-c {
                    x &= !(0xff << (8 * i));
                    x |= i64::from(self.byte()?) << (8 * i);
                }
                x
            }
        })
    }

    fn len(&mut self) -> Result<usize, Error> {
        usize::try_from(self.long()?).map_err(|_| Error::Malformed("negative length"))
    }

    fn reserve(&mut self) -> usize {
        self.objects.push(None);
        self.objects.len() - 1
    }

    fn fill(&mut self, slot: usize, v: Value) -> Value {
        self.objects[slot] = Some(v.clone());
        v
    }

    fn value(&mut self) -> Result<Value, Error> {
        match self.byte()? {
            b'0' => Ok(Value::Nil),
            b'T' => Ok(Value::Bool(true)),
            b'F' => Ok(Value::Bool(false)),
            b'i' => Ok(Value::Int(self.long()?)),
            b'f' => {
                let slot = self.reserve();
                let bytes = self.bytes()?;
                let number = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .ok_or(Error::Malformed("float"))?;
                Ok(self.fill(slot, Value::Float(Rc::new(number))))
            }
            b'l' => {
                let slot = self.reserve();
                let v = self.bignum()?;
                Ok(self.fill(slot, v))
            }
            b'"' => {
                let slot = self.reserve();
                let bytes = self.bytes()?;
                Ok(self.fill(
                    slot,
                    Value::Str(Rc::new(RString {
                        bytes,
                        encoding: Encoding::Binary,
                    })),
                ))
            }
            b':' => self.symbol_body().map(Value::Symbol),
            b';' => self.symlink().map(Value::Symbol),
            b'@' => {
                let i = self.len()?;
                match self.objects.get(i) {
                    Some(Some(v)) => Ok(v.clone()),
                    _ => Err(Error::BadLink(i)),
                }
            }
            b'[' => {
                let slot = self.reserve();
                let n = self.len()?;
                let items = (0..n)
                    .map(|_| self.value())
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(self.fill(slot, Value::Array(Rc::new(items))))
            }
            t @ (b'{' | b'}') => {
                let slot = self.reserve();
                let n = self.len()?;
                let entries = (0..n)
                    .map(|_| Ok((self.value()?, self.value()?)))
                    .collect::<Result<Vec<_>, Error>>()?;
                let default = if t == b'}' { Some(self.value()?) } else { None };
                Ok(self.fill(slot, Value::Hash(Rc::new(RHash { entries, default }))))
            }
            b'I' => self.with_ivars(),
            b'u' => self.time(Vec::new()),
            t => Err(Error::Unsupported(format!("type byte {:?}", t as char))),
        }
    }

    fn bytes(&mut self) -> Result<Vec<u8>, Error> {
        let n = self.len()?;
        Ok(self.take(n)?.to_vec())
    }

    fn bignum(&mut self) -> Result<Value, Error> {
        let negative = match self.byte()? {
            b'+' => false,
            b'-' => true,
            _ => return Err(Error::Malformed("bignum sign")),
        };
        let n = self
            .len()?
            .checked_mul(2)
            .ok_or(Error::Malformed("bignum length"))?;
        let mut mag: u128 = 0;
        for (i, &b) in self.take(n)?.iter().enumerate() {
            if b != 0 && i >= 8 {
                return Err(Error::Unsupported("integer beyond 64 bits".into()));
            }
            if i < 8 {
                mag |= u128::from(b) << (8 * i);
            }
        }
        let v = if negative {
            -(mag as i128)
        } else {
            mag as i128
        };
        i64::try_from(v)
            .map(Value::int)
            .map_err(|_| Error::Unsupported("integer beyond 64 bits".into()))
    }

    fn symbol_body(&mut self) -> Result<String, Error> {
        let bytes = self.bytes()?;
        let name = String::from_utf8(bytes)
            .ok()
            .filter(|s| s.is_ascii())
            .ok_or(Error::Malformed("symbol name"))?;
        self.symbols.push(name.clone());
        Ok(name)
    }

    fn symlink(&mut self) -> Result<String, Error> {
        let i = self.len()?;
        self.symbols.get(i).cloned().ok_or(Error::BadSymlink(i))
    }

    fn symbol(&mut self) -> Result<String, Error> {
        match self.byte()? {
            b':' => self.symbol_body(),
            b';' => self.symlink(),
            _ => Err(Error::Malformed("expected a symbol")),
        }
    }

    fn ivars(&mut self) -> Result<Vec<(String, Value)>, Error> {
        let n = self.len()?;
        (0..n)
            .map(|_| Ok((self.symbol()?, self.value()?)))
            .collect()
    }

    /// `I` wraps a String (whose one ivar is its encoding) or a Time.
    fn with_ivars(&mut self) -> Result<Value, Error> {
        match self.byte()? {
            b'"' => {
                let slot = self.reserve();
                let bytes = self.bytes()?;
                let encoding = match self.ivars()?.as_slice() {
                    [(k, Value::Bool(true))] if k == "E" => Encoding::Utf8,
                    [(k, Value::Bool(false))] if k == "E" => Encoding::UsAscii,
                    other => return Err(Error::Unsupported(format!("string ivars {other:?}"))),
                };
                Ok(self.fill(slot, Value::Str(Rc::new(RString { bytes, encoding }))))
            }
            b'u' => {
                let class = self.symbol()?;
                let packed = self.bytes()?;
                let ivars = self.ivars()?;
                self.time_value(class, packed, ivars)
            }
            t => Err(Error::Unsupported(format!(
                "ivars on type byte {:?}",
                t as char
            ))),
        }
    }

    fn time(&mut self, ivars: Vec<(String, Value)>) -> Result<Value, Error> {
        let class = self.symbol()?;
        let packed = self.bytes()?;
        self.time_value(class, packed, ivars)
    }

    /// Ruby registers a user-dumped object after its ivars, so the Time's slot
    /// comes after any strings inside it.
    fn time_value(
        &mut self,
        class: String,
        packed: Vec<u8>,
        ivars: Vec<(String, Value)>,
    ) -> Result<Value, Error> {
        if class != "Time" {
            return Err(Error::Unsupported(format!("user-dumped class {class}")));
        }
        let packed: [u8; 8] = packed
            .try_into()
            .map_err(|_| Error::Malformed("Time length"))?;
        if packed[3] & 0x80 == 0 {
            return Err(Error::Unsupported("pre-1.8 Time format".into()));
        }
        let slot = self.reserve();
        Ok(self.fill(slot, Value::Time(Rc::new(RTime { packed, ivars }))))
    }
}

struct Writer {
    out: Vec<u8>,
    symbols: HashMap<String, usize>,
    /// Ruby's object table: heap address to index, for back-references.
    objects: HashMap<*const (), usize>,
    count: usize,
}

impl Writer {
    /// Ruby's `w_long`.
    fn long(&mut self, x: i64) {
        match x {
            0 => self.out.push(0),
            1..=122 => self.out.push((x + 5) as u8),
            -123..=-1 => self.out.push((x - 5) as u8),
            _ => {
                let mut buf = Vec::new();
                let mut x = x;
                loop {
                    buf.push((x & 0xff) as u8);
                    x >>= 8;
                    if x == 0 || x == -1 {
                        break;
                    }
                }
                let n = buf.len() as i8;
                self.out.push(if x == 0 { n } else { -n } as u8);
                self.out.extend(buf);
            }
        }
    }

    fn bytes(&mut self, b: &[u8]) {
        self.long(b.len() as i64);
        self.out.extend_from_slice(b);
    }

    fn symbol(&mut self, name: &str) {
        if let Some(&i) = self.symbols.get(name) {
            self.out.push(b';');
            self.long(i as i64);
        } else {
            self.symbols.insert(name.to_owned(), self.symbols.len());
            self.out.push(b':');
            self.bytes(name.as_bytes());
        }
    }

    /// Writes a back-reference and returns true if `ptr` was seen; otherwise
    /// gives it the next index when `register_now`.
    fn link(&mut self, ptr: *const (), register_now: bool) -> bool {
        if let Some(&i) = self.objects.get(&ptr) {
            self.out.push(b'@');
            self.long(i as i64);
            return true;
        }
        if register_now {
            self.remember(ptr);
        }
        false
    }

    fn remember(&mut self, ptr: *const ()) {
        self.objects.insert(ptr, self.count);
        self.count += 1;
    }

    fn value(&mut self, v: &Value) {
        match v {
            Value::Nil => self.out.push(b'0'),
            Value::Bool(true) => self.out.push(b'T'),
            Value::Bool(false) => self.out.push(b'F'),
            Value::Int(n) if SMALL.contains(n) => {
                self.out.push(b'i');
                self.long(*n);
            }
            // Ruby gives a Fixnum written as `l` a table slot but never links it.
            Value::Int(n) => {
                self.count += 1;
                self.bignum(*n);
            }
            Value::Float(n) => {
                if !self.link(Rc::as_ptr(n).cast(), true) {
                    self.out.push(b'f');
                    let text = if n.is_nan() {
                        "nan".to_owned()
                    } else if n.is_finite() && (**n != 0.0 && (n.to_string().ends_with('0') || n.abs() < 1e-4)) {
                        format!("{:e}", **n)
                    } else {
                        n.to_string()
                    };
                    self.bytes(text.as_bytes());
                }
            }
            Value::Bignum(n) => {
                if !self.link(Rc::as_ptr(n).cast(), true) {
                    self.bignum(**n);
                }
            }
            Value::Str(s) => {
                if self.link(Rc::as_ptr(s).cast(), true) {
                    return;
                }
                let flag = match s.encoding {
                    Encoding::Binary => None,
                    Encoding::Utf8 => Some(true),
                    Encoding::UsAscii => Some(false),
                };
                if flag.is_some() {
                    self.out.push(b'I');
                }
                self.out.push(b'"');
                self.bytes(&s.bytes);
                if let Some(utf8) = flag {
                    self.long(1);
                    self.symbol("E");
                    self.value(&Value::Bool(utf8));
                }
            }
            Value::Symbol(name) => self.symbol(name),
            Value::Array(items) => {
                if self.link(Rc::as_ptr(items).cast(), true) {
                    return;
                }
                self.out.push(b'[');
                self.long(items.len() as i64);
                for item in items.iter() {
                    self.value(item);
                }
            }
            Value::Hash(h) => {
                if self.link(Rc::as_ptr(h).cast(), true) {
                    return;
                }
                self.out.push(if h.default.is_some() { b'}' } else { b'{' });
                self.long(h.entries.len() as i64);
                for (k, v) in &h.entries {
                    self.value(k);
                    self.value(v);
                }
                if let Some(d) = &h.default {
                    self.value(d);
                }
            }
            Value::Time(t) => {
                let ptr = Rc::as_ptr(t).cast();
                if self.link(ptr, false) {
                    return;
                }
                if !t.ivars.is_empty() {
                    self.out.push(b'I');
                }
                self.out.push(b'u');
                self.symbol("Time");
                self.bytes(&t.packed);
                if !t.ivars.is_empty() {
                    self.long(t.ivars.len() as i64);
                    for (k, v) in &t.ivars {
                        self.symbol(k);
                        self.value(v);
                    }
                }
                self.remember(ptr);
            }
        }
    }

    fn bignum(&mut self, n: i64) {
        self.out.push(b'l');
        self.out.push(if n < 0 { b'-' } else { b'+' });
        let mag = n.unsigned_abs().to_le_bytes();
        let used = 8 - mag.iter().rev().take_while(|&&b| b == 0).count();
        let shorts = used.div_ceil(2);
        self.long(shorts as i64);
        self.out.extend_from_slice(&mag[..shorts * 2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_float_references_survive_session_round_trip() {
        // Ruby 3.4 Marshal.dump([1.25, 1.25, -0.0, 1e-8, 1e22])
        let bytes = b"\x04\x08[\nf\t1.25@\x06f\x07-0f\t1e-8f\t1e22";
        assert_eq!(encode(&decode(bytes).unwrap()), bytes);
        assert!(decode(b"\x04\x08f\x08bad").is_err());
    }
}
