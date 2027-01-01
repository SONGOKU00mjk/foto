//! Minimal binary encoding helpers for cache/state files.

#[derive(Debug, Default)]
pub struct Encoder {
    buf: Vec<u8>,
}

impl Encoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bytes(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
    }

    pub fn opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(s) => {
                self.u8(1);
                self.str(s);
            }
            None => self.u8(0),
        }
    }

    pub fn opt_u64(&mut self, v: Option<u64>) {
        match v {
            Some(v) => {
                self.u8(1);
                self.u64(v);
            }
            None => self.u8(0),
        }
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

pub struct Decoder<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Decoder { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let end = self.pos.checked_add(n).ok_or("truncated input")?;
        if end > self.data.len() {
            return Err("truncated input");
        }
        let out = &self.data[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    /// Raw bytes, for formats that store arbitrary (possibly non-UTF-8) data.
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        self.take(n)
    }

    pub fn u8(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }

    pub fn u32(&mut self) -> Result<u32, &'static str> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn u64(&mut self) -> Result<u64, &'static str> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    pub fn i64(&mut self) -> Result<i64, &'static str> {
        Ok(self.u64()? as i64)
    }

    pub fn str(&mut self) -> Result<String, &'static str> {
        let len = self.u32()? as usize;
        // Guard against absurd lengths from corrupt files.
        if len > 64 * 1024 * 1024 {
            return Err("string too large");
        }
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| "invalid utf-8")
    }

    pub fn opt_str(&mut self) -> Result<Option<String>, &'static str> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.str()?)),
            _ => Err("invalid optional marker"),
        }
    }

    pub fn opt_u64(&mut self) -> Result<Option<u64>, &'static str> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.u64()?)),
            _ => Err("invalid optional marker"),
        }
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_rejects_overflowing_lengths_without_panicking() {
        let mut dec = Decoder::new(b"abcd");
        assert!(dec.bytes(usize::MAX).is_err());
        assert_eq!(dec.remaining(), 4);
        assert_eq!(dec.bytes(4).unwrap(), b"abcd");
        assert!(dec.bytes(1).is_err());
        assert_eq!(dec.remaining(), 0);
        // A corrupt length prefix larger than the buffer is a clean error,
        // not an overflow or allocation; the absurd-length guard fires first.
        let mut dec = Decoder::new(&[0xff, 0xff, 0xff, 0xff, b'x']);
        assert_eq!(dec.str().unwrap_err(), "string too large");
        // A plausible-but-truncated length is reported as truncated input.
        let mut dec = Decoder::new(&[5, 0, 0, 0, b'x']);
        assert_eq!(dec.str().unwrap_err(), "truncated input");
    }

    #[test]
    fn encoder_decoder_roundtrip() {
        let mut enc = Encoder::new();
        enc.u8(7);
        enc.u32(0x1234_5678);
        enc.u64(0xdead_beef_cafe_f00d);
        enc.i64(-5);
        enc.str("hello");
        enc.opt_str(Some("x"));
        enc.opt_str(None);
        enc.opt_u64(Some(9));
        enc.opt_u64(None);
        let bytes = enc.into_vec();
        let mut dec = Decoder::new(&bytes);
        assert_eq!(dec.u8().unwrap(), 7);
        assert_eq!(dec.u32().unwrap(), 0x1234_5678);
        assert_eq!(dec.u64().unwrap(), 0xdead_beef_cafe_f00d);
        assert_eq!(dec.i64().unwrap(), -5);
        assert_eq!(dec.str().unwrap(), "hello");
        assert_eq!(dec.opt_str().unwrap(), Some("x".to_string()));
        assert_eq!(dec.opt_str().unwrap(), None);
        assert_eq!(dec.opt_u64().unwrap(), Some(9));
        assert_eq!(dec.opt_u64().unwrap(), None);
        assert_eq!(dec.remaining(), 0);
    }
}
