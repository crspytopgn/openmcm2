//! Share codes: a few bytes as text a player can paste in a chat or read
//! out, `KIND-XXXX-XXXX-...`. KIND is a short word saying what the code
//! holds (`SETS` the launcher's settings, `RIDE` the computer riders,
//! `SPOT` Practice spawn markers, `PHYS` a physics preset); the rest is
//! Crockford base32 of a version byte, the bytes and a check byte (the
//! sum of the bytes before it, mod 256, xor 0x5A), in groups of four.
//! Reading ignores case, dashes and spaces, and takes I and L for 1 and
//! O for 0, as Crockford's alphabet has none of them (nor U).

/// The version byte every code starts with.
pub const VERSION: u8 = 1;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn check(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |s, b| s.wrapping_add(*b)) ^ 0x5A
}

/// `data` as a code of `kind` (a short word, uppercased).
pub fn encode(kind: &str, data: &[u8]) -> String {
    let mut bytes = Vec::with_capacity(data.len() + 2);
    bytes.push(VERSION);
    bytes.extend_from_slice(data);
    bytes.push(check(&bytes));
    let mut chars = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in bytes {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            chars.push(ALPHABET[((acc >> bits) & 31) as usize]);
        }
        acc &= (1 << bits) - 1;
    }
    if bits > 0 {
        chars.push(ALPHABET[((acc << (5 - bits)) & 31) as usize]);
    }
    let mut out = kind.trim().to_ascii_uppercase();
    for group in chars.chunks(4) {
        out.push('-');
        out.push_str(std::str::from_utf8(group).unwrap());
    }
    out
}

/// A code's kind (uppercased) and bytes, if it reads and its check byte
/// matches (a mistyped code doesn't).
pub fn decode(text: &str) -> Option<(String, Vec<u8>)> {
    let text = text.trim();
    let (kind, rest) = text.split_once(['-', ' '])?;
    let kind = kind.trim().to_ascii_uppercase();
    if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut bytes = Vec::new();
    for c in rest.chars().filter(|c| !matches!(c, '-' | ' ' | '\t' | '\n' | '\r')) {
        let c = match c.to_ascii_uppercase() {
            'I' | 'L' => '1',
            'O' => '0',
            c => c,
        };
        let v = ALPHABET.iter().position(|&a| a as char == c)? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push((acc >> bits) as u8);
        }
        acc &= (1 << bits) - 1;
    }
    let (&sum, body) = bytes.split_last()?;
    if body.first() != Some(&VERSION) || check(body) != sum {
        return None;
    }
    Some((kind, body[1..].to_vec()))
}

/// A code's bytes if it is one of `kind`.
pub fn decode_kind(text: &str, kind: &str) -> Option<Vec<u8>> {
    decode(text).filter(|(k, _)| k.eq_ignore_ascii_case(kind)).map(|(_, d)| d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        for data in [&b""[..], b"x", b"hello there", &[0, 255, 1, 128, 7][..], &[9; 200][..]] {
            let c = encode("phys", data);
            assert!(c.starts_with("PHYS-"));
            assert_eq!(decode(&c), Some(("PHYS".to_string(), data.to_vec())));
            assert_eq!(decode(&c.to_lowercase().replace('-', " ")).unwrap().1, data);
        }
    }

    #[test]
    fn crockford_reads_lookalikes_and_spots_typos() {
        let c = encode("SETS", b"ride");
        let looked = c.replace('1', "l").replace('0', "o");
        assert_eq!(decode_kind(&looked, "sets").unwrap(), b"ride");
        assert!(decode_kind(&c, "RIDE").is_none());
        // One character changed: the check byte catches it.
        let mut typo: Vec<char> = c.chars().collect();
        let i = typo.len() - 3;
        typo[i] = if typo[i] == 'A' { 'B' } else { 'A' };
        assert!(decode(&typo.into_iter().collect::<String>()).is_none());
        assert!(decode("nonsense").is_none());
        assert!(decode("SETS-UUUU").is_none());
    }
}
