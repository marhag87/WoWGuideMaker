//! Bob Jenkins' `hashlittle2` (lookup3), which the root manifest uses for path hashes.

fn mix(a: &mut u32, b: &mut u32, c: &mut u32) {
    *a = a.wrapping_sub(*c) ^ c.rotate_left(4);
    *c = c.wrapping_add(*b);
    *b = b.wrapping_sub(*a) ^ a.rotate_left(6);
    *a = a.wrapping_add(*c);
    *c = c.wrapping_sub(*b) ^ b.rotate_left(8);
    *b = b.wrapping_add(*a);
    *a = a.wrapping_sub(*c) ^ c.rotate_left(16);
    *c = c.wrapping_add(*b);
    *b = b.wrapping_sub(*a) ^ a.rotate_left(19);
    *a = a.wrapping_add(*c);
    *c = c.wrapping_sub(*b) ^ b.rotate_left(4);
    *b = b.wrapping_add(*a);
}

fn final_mix(a: &mut u32, b: &mut u32, c: &mut u32) {
    *c = (*c ^ *b).wrapping_sub(b.rotate_left(14));
    *a = (*a ^ *c).wrapping_sub(c.rotate_left(11));
    *b = (*b ^ *a).wrapping_sub(a.rotate_left(25));
    *c = (*c ^ *b).wrapping_sub(b.rotate_left(16));
    *a = (*a ^ *c).wrapping_sub(c.rotate_left(4));
    *b = (*b ^ *a).wrapping_sub(a.rotate_left(14));
    *c = (*c ^ *b).wrapping_sub(b.rotate_left(24));
}

fn word(bytes: &[u8]) -> u32 {
    let mut word = [0; 4];
    word[..bytes.len().min(4)].copy_from_slice(&bytes[..bytes.len().min(4)]);
    u32::from_le_bytes(word)
}

/// `hashlittle2(key, pc, pb)`: returns `(c, b)`, the primary and secondary hash.
pub fn hashlittle2(key: &[u8], pc: u32, pb: u32) -> (u32, u32) {
    let mut a = 0xdead_beef_u32
        .wrapping_add(key.len() as u32)
        .wrapping_add(pc);
    let mut b = a;
    let mut c = a.wrapping_add(pb);
    let mut rest = key;
    while rest.len() > 12 {
        a = a.wrapping_add(word(&rest[0..4]));
        b = b.wrapping_add(word(&rest[4..8]));
        c = c.wrapping_add(word(&rest[8..12]));
        mix(&mut a, &mut b, &mut c);
        rest = &rest[12..];
    }
    if rest.is_empty() {
        return (c, b);
    }
    let mut tail = [0; 12];
    tail[..rest.len()].copy_from_slice(rest);
    a = a.wrapping_add(word(&tail[0..4]));
    b = b.wrapping_add(word(&tail[4..8]));
    c = c.wrapping_add(word(&tail[8..12]));
    final_mix(&mut a, &mut b, &mut c);
    (c, b)
}

/// The root manifest's hash of a file path: upper case, backslashes.
pub fn path_hash(path: &str) -> u64 {
    let normal: String = path
        .chars()
        .map(|char| match char {
            '/' => '\\',
            other => other.to_ascii_uppercase(),
        })
        .collect();
    let (c, b) = hashlittle2(normal.as_bytes(), 0, 0);
    (u64::from(c) << 32) | u64::from(b)
}

#[cfg(test)]
mod tests {
    use super::hashlittle2;
    use super::path_hash;

    /// The test vectors from lookup3.c's driver.
    #[test]
    fn matches_lookup3() {
        assert_eq!(hashlittle2(b"", 0, 0), (0xdead_beef, 0xdead_beef));
        assert_eq!(hashlittle2(b"", 0, 0xdead_beef), (0xbd5b_7dde, 0xdead_beef));
        assert_eq!(
            hashlittle2(b"", 0xdead_beef, 0xdead_beef),
            (0x9c09_3ccd, 0xbd5b_7dde)
        );
        let text = b"Four score and seven years ago";
        assert_eq!(hashlittle2(text, 0, 0), (0x1777_0551, 0xce72_26e6));
        assert_eq!(hashlittle2(text, 0, 1), (0xe360_7cae, 0xbd37_1de4));
        assert_eq!(hashlittle2(text, 1, 0), (0xcd62_8161, 0x6cbe_a4b3));
    }

    #[test]
    fn path_hashes_ignore_case_and_slashes() {
        assert_eq!(
            path_hash("World/Maps/Kalimdor/Kalimdor.wdt"),
            path_hash("WORLD\\MAPS\\KALIMDOR\\KALIMDOR.WDT")
        );
    }
}
