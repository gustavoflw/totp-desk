//! Time-based one-time codes (RFC 6238).
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

pub struct Key {
    secret: Zeroizing<Vec<u8>>,
    digits: u32,
    period: u64,
    algorithm: Algorithm,
    steam: bool,
}

const STEAM: &[u8] = b"23456789BCDFGHJKMNPQRTVWXY";

fn base32_decode(text: &str) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let clean = text.trim_end_matches(|c: char| c == '=' || c.is_whitespace());
    let (mut bits, mut value) = (0u32, 0u32);
    let mut bytes = Zeroizing::new(Vec::with_capacity(clean.len()));
    for c in clean.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let index = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return Err("Invalid key"),
        };
        value = ((value << 5) | index) & 0xfff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push((value >> bits) as u8);
        }
    }
    if bytes.is_empty() {
        return Err("Invalid key");
    }
    Ok(bytes)
}

pub fn percent_decode(text: &str) -> String {
    // Never longer than the input, so it does not move and leave copies behind.
    let mut out = Zeroizing::new(Vec::with_capacity(text.len()));
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        let hex = tail
            .get(..2)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(decoded) if byte == b'%' => {
                out.push(decoded);
                rest = &tail[2..];
            }
            _ => {
                out.push(byte);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'@' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Accepts what Bitwarden's "Authenticator key" field accepts:
/// a bare base32 key, an otpauth://totp/ link, or steam://KEY.
pub fn parse_key(raw: &str) -> Result<Key, &'static str> {
    let text = raw.trim();
    let lower = text.to_ascii_lowercase();
    let mut key = Key {
        secret: Zeroizing::new(Vec::new()),
        digits: 6,
        period: 30,
        algorithm: Algorithm::Sha1,
        steam: false,
    };

    if lower.starts_with("steam://") {
        key.secret = base32_decode(&text[8..])?;
        key.digits = 5;
        key.steam = true;
    } else if lower.starts_with("otpauth://") {
        if !lower.starts_with("otpauth://totp/") {
            return Err("Only time-based codes are supported");
        }
        let query = text.split_once('?').map_or("", |(_, q)| q);
        for (name, value) in query.split('&').filter_map(|p| p.split_once('=')) {
            let value = Zeroizing::new(percent_decode(value));
            match name.to_ascii_lowercase().as_str() {
                "secret" => key.secret = base32_decode(&value)?,
                "digits" => key.digits = value.parse().map_err(|_| "Unsupported code length")?,
                "period" => key.period = value.parse().map_err(|_| "Unsupported period")?,
                "algorithm" => {
                    key.algorithm = match value.to_ascii_lowercase().as_str() {
                        "sha1" => Algorithm::Sha1,
                        "sha256" => Algorithm::Sha256,
                        "sha512" => Algorithm::Sha512,
                        _ => return Err("Unsupported algorithm"),
                    }
                }
                _ => {}
            }
        }
        if key.secret.is_empty() {
            return Err("Invalid key");
        }
        if !(6..=8).contains(&key.digits) {
            return Err("Unsupported code length");
        }
        if key.period == 0 {
            return Err("Unsupported period");
        }
    } else {
        key.secret = base32_decode(text)?;
    }
    Ok(key)
}

macro_rules! hmac {
    ($hash:ty, $secret:expr, $data:expr) => {{
        let mut mac = Hmac::<$hash>::new_from_slice($secret).expect("HMAC takes any key length");
        mac.update($data);
        mac.finalize().into_bytes().to_vec()
    }};
}

impl Key {
    /// The key as a link Bitwarden accepts, keeping every setting.
    pub fn link(&self, issuer: &str, account: &str, secret: &str) -> Zeroizing<String> {
        let algorithm = match self.algorithm {
            Algorithm::Sha1 => "SHA1",
            Algorithm::Sha256 => "SHA256",
            Algorithm::Sha512 => "SHA512",
        };
        let (issuer, account) = (percent_encode(issuer), percent_encode(account));
        let separator = if issuer.is_empty() { "" } else { ":" };
        Zeroizing::new(format!(
            "otpauth://totp/{issuer}{separator}{account}?secret={secret}&issuer={issuer}&algorithm={algorithm}&digits={}&period={}",
            self.digits, self.period
        ))
    }

    /// Whether both keys always produce the same codes.
    pub fn same_as(&self, other: &Key) -> bool {
        *self.secret == *other.secret
            && self.digits == other.digits
            && self.period == other.period
            && std::mem::discriminant(&self.algorithm) == std::mem::discriminant(&other.algorithm)
            && self.steam == other.steam
    }

    /// How many seconds each code lasts.
    pub fn period(&self) -> u64 {
        self.period
    }

    /// Returns the code at `unix_seconds` and how many seconds it stays valid.
    pub fn code(&self, unix_seconds: u64) -> (String, u64) {
        let counter = (unix_seconds / self.period).to_be_bytes();
        let hash = match self.algorithm {
            Algorithm::Sha1 => hmac!(Sha1, &self.secret, &counter),
            Algorithm::Sha256 => hmac!(Sha256, &self.secret, &counter),
            Algorithm::Sha512 => hmac!(Sha512, &self.secret, &counter),
        };
        let offset = (hash[hash.len() - 1] & 0x0f) as usize;
        let word = [hash[offset], hash[offset + 1], hash[offset + 2], hash[offset + 3]];
        let mut number = u32::from_be_bytes(word) & 0x7fff_ffff;

        let code = if self.steam {
            (0..self.digits)
                .map(|_| {
                    let c = STEAM[number as usize % STEAM.len()] as char;
                    number /= STEAM.len() as u32;
                    c
                })
                .collect()
        } else {
            format!("{:0width$}", number % 10u32.pow(self.digits), width = self.digits as usize)
        };
        (code, self.period - unix_seconds % self.period)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base32(data: &[u8]) -> String {
        let bits: String = data.iter().map(|b| format!("{b:08b}")).collect();
        bits.as_bytes()
            .chunks(5)
            .map(|chunk| {
                let group = format!("{:0<5}", std::str::from_utf8(chunk).unwrap());
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[usize::from_str_radix(&group, 2).unwrap()] as char
            })
            .collect()
    }

    // Published test values from RFC 6238, appendix B.
    #[test]
    fn matches_rfc_6238() {
        for (algorithm, length, early, late) in [
            ("sha1", 20, "94287082", "89005924"),
            ("sha256", 32, "46119246", "91819424"),
            ("sha512", 64, "90693936", "93441116"),
        ] {
            let seed: Vec<u8> = b"1234567890".iter().copied().cycle().take(length).collect();
            let uri = format!("otpauth://totp/x?secret={}&digits=8&algorithm={algorithm}", base32(&seed));
            let key = parse_key(&uri).unwrap();
            assert_eq!(key.code(59).0, early);
            assert_eq!(key.code(1_234_567_890).0, late);
        }
    }

    #[test]
    fn accepts_spaced_and_steam_keys() {
        let spaced = parse_key("jbsw y3dp ehpk 3pxp").unwrap();
        assert_eq!(spaced.secret, parse_key("JBSWY3DPEHPK3PXP").unwrap().secret);
        let (code, _) = parse_key("steam://JBSWY3DPEHPK3PXP").unwrap().code(0);
        assert!(code.len() == 5 && code.bytes().all(|b| STEAM.contains(&b)));
    }

    #[test]
    fn rejects_bad_keys() {
        for bad in ["", "not a key!", "otpauth://hotp/x?secret=JBSWY3DP", "otpauth://totp/x"] {
            assert!(parse_key(bad).is_err(), "{bad}");
        }
    }
}
