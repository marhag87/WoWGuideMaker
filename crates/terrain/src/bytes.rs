//! A bounds-checked cursor over a byte slice.

use crate::Result;
use crate::format_error;

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    what: &'static str,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], what: &'static str) -> Self {
        Self { data, pos: 0, what }
    }

    pub fn at(data: &'a [u8], pos: usize, what: &'static str) -> Self {
        Self { data, pos, what }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|end| *end <= self.data.len());
        let Some(end) = end else {
            return Err(format_error(
                self.what,
                format!(
                    "needs {len} bytes at offset {}, has {}",
                    self.pos,
                    self.remaining()
                ),
            ));
        };
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    pub fn skip(&mut self, len: usize) -> Result<()> {
        self.take(len).map(|_| ())
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u16_le(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub fn u16_be(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub fn u32_le(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub fn u32_be(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub fn i32_le(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    pub fn u64_le(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    pub fn f32_le(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    /// A big-endian unsigned integer of `len` bytes (at most 8).
    pub fn uint_be(&mut self, len: usize) -> Result<u64> {
        Ok(self
            .take(len)?
            .iter()
            .fold(0, |value, byte| (value << 8) | u64::from(*byte)))
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn parse_hex<const N: usize>(text: &str, what: &'static str) -> Result<[u8; N]> {
    let text = text.trim();
    if text.len() != N * 2 || !text.is_ascii() {
        return Err(format_error(what, format!("bad key {text:?}")));
    }
    let mut out = [0; N];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| format_error(what, format!("bad key {text:?}")))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::Reader;
    use super::hex;
    use super::parse_hex;

    #[test]
    fn reads_both_byte_orders() -> TestResult {
        let data = [1, 2, 3, 4, 5];
        let mut reader = Reader::new(&data, "test");
        assert_eq!(reader.u16_be()?, 0x0102);
        assert_eq!(reader.u16_le()?, 0x0403);
        assert_eq!(reader.remaining(), 1);
        assert!(reader.u16_le().is_err());
        let mut reader = Reader::new(&data, "test");
        assert_eq!(reader.uint_be(5)?, 0x01_0203_0405);
        Ok(())
    }

    #[test]
    fn hex_round_trips() -> TestResult {
        let key: [u8; 4] = parse_hex("00ff10Ab", "test")?;
        assert_eq!(key, [0, 0xff, 0x10, 0xab]);
        assert_eq!(hex(&key), "00ff10ab");
        assert!(parse_hex::<4>("00ff10", "test").is_err());
        Ok(())
    }
}
