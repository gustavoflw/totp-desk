//! Reads authenticator keys out of QR codes. Nothing here writes anywhere.
//! Understands the `otpauth://` code a website shows during 2FA setup, and Google
//! Authenticator's `otpauth-migration://` export (a small protobuf message).
use crate::totp::{Key, parse_key, percent_decode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::{DynamicImage, GrayImage, ImageReader, imageops};
use std::collections::BTreeSet;
use std::path::Path;
use zeroize::Zeroizing;

/// The text of one QR code. It usually holds a secret.
pub type QrText = Zeroizing<String>;

pub struct Found {
    pub issuer: String,
    pub account: String,
    /// The secret in base32, as a website would show it.
    pub secret: Zeroizing<String>,
    /// Why the key cannot be used, if it cannot.
    pub key: Result<Key, &'static str>,
}

/// A Google Authenticator export too large for one QR code.
pub struct Batch {
    id: u64,
    pub size: u64,
    pub seen: BTreeSet<u64>,
}

#[derive(Default)]
pub struct Collection {
    pub keys: Vec<Found>,
    pub batches: Vec<Batch>,
}

impl Collection {
    /// Adds the keys in one QR code and returns how many were new.
    pub fn add(&mut self, text: &str) -> Result<usize, &'static str> {
        let text = text.trim();
        let lower = text.get(..24.min(text.len())).unwrap_or("").to_ascii_lowercase();
        if lower.starts_with("otpauth-migration://") {
            self.add_export(text)
        } else if lower.starts_with("otpauth://") {
            Ok(usize::from(self.push(from_link(text)?)))
        } else {
            Err("Not a two-factor authentication QR code")
        }
    }

    fn push(&mut self, found: Found) -> bool {
        let known = self.keys.iter().any(|k| {
            k.issuer == found.issuer
                && k.account == found.account
                && match (&k.key, &found.key) {
                    (Ok(a), Ok(b)) => a.same_as(b),
                    _ => *k.secret == *found.secret,
                }
        });
        if !known {
            self.keys.push(found);
        }
        !known
    }

    fn add_export(&mut self, link: &str) -> Result<usize, &'static str> {
        const BAD: &str = "This Google Authenticator export is damaged";
        let data = query(link).find(|(name, _)| name == "data").ok_or(BAD)?.1;
        let bytes = Zeroizing::new(STANDARD.decode(data.as_bytes()).map_err(|_| BAD)?);

        let (mut entries, mut size, mut index, mut id) = (Vec::new(), 0, 0, 0);
        for (field, value) in Fields(&bytes) {
            match (field, value) {
                (1, Value::Bytes(entry)) => entries.push(from_export(entry)),
                (3, Value::Number(n)) => size = n,
                (4, Value::Number(n)) => index = n,
                (5, Value::Number(n)) => id = n,
                _ => {}
            }
        }
        if entries.is_empty() {
            return Err(BAD);
        }
        if size > 1 && index < size {
            match self.batches.iter_mut().find(|b| b.id == id) {
                Some(batch) => _ = batch.seen.insert(index),
                None => self.batches.push(Batch { id, size, seen: BTreeSet::from([index]) }),
            }
        }
        Ok(entries.into_iter().map(|entry| usize::from(self.push(entry))).sum())
    }
}

/// The percent-decoded `name=value` pairs after the `?`.
fn query(link: &str) -> impl Iterator<Item = (String, Zeroizing<String>)> {
    link.split_once('?')
        .map_or("", |(_, q)| q)
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_ascii_lowercase(), Zeroizing::new(percent_decode(value))))
}

/// Splits an "Issuer:account" label.
fn names(label: &str, issuer: &str) -> (String, String) {
    match label.split_once(':') {
        Some((prefix, account)) if issuer.is_empty() || prefix.trim() == issuer => {
            (prefix.trim().to_owned(), account.trim().to_owned())
        }
        _ => (issuer.to_owned(), label.trim().to_owned()),
    }
}

fn from_link(link: &str) -> Result<Found, &'static str> {
    let rest = &link["otpauth://".len()..];
    let path = rest.split_once('?').map_or(rest, |(path, _)| path);
    let label = percent_decode(path.split_once('/').map_or("", |(_, label)| label));
    let mut secret = Zeroizing::new(String::new());
    let mut issuer = String::new();
    for (name, value) in query(link) {
        match name.as_str() {
            "secret" => secret = Zeroizing::new(value.to_ascii_uppercase()),
            "issuer" => issuer = value.to_string(),
            _ => {}
        }
    }
    if secret.is_empty() {
        return Err("This QR code has no secret key");
    }
    let (issuer, account) = names(&label, &issuer);
    Ok(Found { issuer, account, secret, key: parse_key(link) })
}

fn from_export(entry: &[u8]) -> Found {
    let (mut secret, mut name, mut issuer) = (Zeroizing::new(String::new()), String::new(), String::new());
    let (mut algorithm, mut digits, mut kind) = (0, 0, 0);
    for (field, value) in Fields(entry) {
        match (field, value) {
            (1, Value::Bytes(b)) => secret = base32_encode(b),
            (2, Value::Bytes(b)) => name = String::from_utf8_lossy(b).into_owned(),
            (3, Value::Bytes(b)) => issuer = String::from_utf8_lossy(b).into_owned(),
            (4, Value::Number(n)) => algorithm = n,
            (5, Value::Number(n)) => digits = n,
            (6, Value::Number(n)) => kind = n,
            _ => {}
        }
    }
    // Zero means "not said", which Google Authenticator treats as SHA-1 and six digits.
    let algorithm = match algorithm {
        0 | 1 => Ok("SHA1"),
        2 => Ok("SHA256"),
        3 => Ok("SHA512"),
        _ => Err("Unsupported algorithm"),
    };
    let digits = if digits == 2 { 8 } else { 6 };
    let key = match (kind, algorithm) {
        (1, _) => Err("Counter-based (HOTP) codes are not supported"),
        (_, Err(reason)) => Err(reason),
        (_, Ok(algorithm)) => {
            let link = Zeroizing::new(format!(
                "otpauth://totp/x?secret={}&digits={digits}&algorithm={algorithm}",
                secret.as_str()
            ));
            parse_key(&link)
        }
    };
    let (issuer, account) = names(&name, &issuer);
    Found { issuer, account, secret, key }
}

fn base32_encode(data: &[u8]) -> Zeroizing<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = Zeroizing::new(String::with_capacity(data.len() * 8 / 5 + 1));
    let (mut value, mut bits) = (0u32, 0);
    for &byte in data {
        value = ((value << 8) | u32::from(byte)) & 0xfff;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[(value >> bits) as usize & 31] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[(value << (5 - bits)) as usize & 31] as char);
    }
    out
}

enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

/// Walks the fields of a protobuf message, stopping at anything malformed.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first()?;
            self.0 = rest;
            number |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(number);
            }
        }
        None
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u64, Value<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let tag = self.varint()?;
        let value = match tag & 7 {
            0 => Value::Number(self.varint()?),
            2 => {
                let length = usize::try_from(self.varint()?).ok()?;
                let (bytes, rest) = self.0.split_at_checked(length)?;
                self.0 = rest;
                Value::Bytes(bytes)
            }
            _ => return None,
        };
        Some((tag >> 3, value))
    }
}

/// Every QR code that can be read in an image file.
pub fn read_file(path: &Path) -> Result<Vec<QrText>, &'static str> {
    const BAD: &str = "Could not open this as an image (PNG, JPEG, WebP, GIF or BMP)";
    let image = ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|_| BAD)?
        .decode()
        .map_err(|_| BAD)?;
    Ok(read_image(&image))
}

pub fn read_image(image: &DynamicImage) -> Vec<QrText> {
    // Transparent areas count as white paper.
    let rgba = image.to_rgba8();
    let gray = GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0.map(u32::from);
        let luma = (r * 299 + g * 587 + b * 114) / 1000;
        image::Luma([((luma * a + 255 * (255 - a)) / 255) as u8])
    });

    // Photos often read better smaller, tiny pictures larger, and dark themes inverted.
    let longest = gray.width().max(gray.height()).max(1);
    for target in [longest, 1600, 1000, 700, longest * 2] {
        if target != longest && (target > longest * 2 || target > 2400) {
            continue;
        }
        let scale = |side: u32| (u64::from(side) * u64::from(target) / u64::from(longest)).max(1) as u32;
        let mut sized = if target == longest {
            gray.clone()
        } else {
            imageops::resize(&gray, scale(gray.width()), scale(gray.height()), imageops::FilterType::Triangle)
        };
        for _ in 0..2 {
            let found = detect(&sized);
            if !found.is_empty() {
                return found;
            }
            imageops::invert(&mut sized);
        }
    }
    Vec::new()
}

/// A quick single pass, for camera pictures that will be followed by more.
pub fn scan_frame(gray: &GrayImage) -> Vec<QrText> {
    detect(gray)
}

fn detect(gray: &GrayImage) -> Vec<QrText> {
    let (width, height) = (gray.width() as usize, gray.height() as usize);
    rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| gray.get_pixel(x as u32, y as u32).0[0])
        .detect_grids()
        .iter()
        .filter_map(|grid| grid.decode().ok())
        .map(|(_, text)| Zeroizing::new(text))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(out: &mut Vec<u8>, mut n: u64) {
        while n >= 0x80 {
            out.push(n as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
    }

    fn bytes(out: &mut Vec<u8>, field: u64, data: &[u8]) {
        varint(out, field << 3 | 2);
        varint(out, data.len() as u64);
        out.extend_from_slice(data);
    }

    fn number(out: &mut Vec<u8>, field: u64, n: u64) {
        varint(out, field << 3);
        varint(out, n);
    }

    /// A made-up export of `count` accounts, as QR code number `index` of `size`.
    fn export(first: u8, count: u8, index: u64, size: u64) -> String {
        let mut payload = Vec::new();
        for i in first..first + count {
            let mut entry = Vec::new();
            bytes(&mut entry, 1, &[i + 1; 20]);
            bytes(&mut entry, 2, format!("user{i}@example.com").as_bytes());
            bytes(&mut entry, 3, format!("Example {i}").as_bytes());
            number(&mut entry, 4, 1);
            number(&mut entry, 5, 1);
            number(&mut entry, 6, 2);
            bytes(&mut payload, 1, &entry);
        }
        number(&mut payload, 2, 1);
        number(&mut payload, 3, size);
        number(&mut payload, 4, index);
        number(&mut payload, 5, 1234);
        let data = STANDARD.encode(payload).replace('+', "%2B").replace('/', "%2F").replace('=', "%3D");
        format!("otpauth-migration://offline?data={data}")
    }

    fn picture(text: &str, module: u32) -> GrayImage {
        let code = qrcode::QrCode::new(text).unwrap();
        let width = code.width() as u32;
        let colors = code.to_colors();
        GrayImage::from_fn((width + 8) * module, (width + 8) * module, |x, y| {
            let (col, row) = ((x / module).wrapping_sub(4), (y / module).wrapping_sub(4));
            let dark = col < width && row < width && colors[(row * width + col) as usize] == qrcode::Color::Dark;
            image::Luma([if dark { 0 } else { 255 }])
        })
    }

    #[test]
    fn encodes_base32() {
        assert_eq!(base32_encode(b"foobar").as_str(), "MZXW6YTBOI");
    }

    #[test]
    fn reads_a_setup_link() {
        let mut all = Collection::default();
        let link = "otpauth://totp/Example%20Bank:me%40example.com?secret=jbswy3dpehpk3pxp&issuer=Example%20Bank&digits=8";
        assert_eq!(all.add(link), Ok(1));
        assert_eq!(all.add(link), Ok(0));
        let found = &all.keys[0];
        assert_eq!((found.issuer.as_str(), found.account.as_str()), ("Example Bank", "me@example.com"));
        assert_eq!(found.secret.as_str(), "JBSWY3DPEHPK3PXP");
        assert_eq!(found.key.as_ref().ok().unwrap().code(0).0.len(), 8);
        assert!(all.add("https://example.com").is_err());
        assert!(all.add("otpauth://totp/x").is_err());
    }

    #[test]
    fn reads_a_split_export_from_pictures() {
        let mut all = Collection::default();
        for (index, first) in [(1, 10), (0, 0)] {
            let image = DynamicImage::ImageLuma8(picture(&export(first, 10, index, 3), 4));
            let texts = read_image(&image);
            assert_eq!(texts.len(), 1, "QR code {index} was not read");
            assert_eq!(all.add(&texts[0]), Ok(10));
        }
        assert_eq!(all.keys.len(), 20);
        assert_eq!((all.batches[0].seen.len(), all.batches[0].size), (2, 3));
        let found = &all.keys[0];
        assert_eq!(found.account, "user10@example.com");
        let same = parse_key(&found.secret).unwrap();
        assert!(found.key.as_ref().ok().unwrap().same_as(&same));
    }

    #[test]
    fn reads_a_tilted_inverted_picture() {
        let mut canvas = GrayImage::from_pixel(900, 900, image::Luma([255]));
        let code = picture("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP", 8);
        imageops::overlay(&mut canvas, &code, 250, 250);
        let (sin, cos) = 0.2f32.sin_cos();
        let mut tilted = GrayImage::from_fn(900, 900, |x, y| {
            let (dx, dy) = (x as f32 - 450.0, y as f32 - 450.0);
            let (sx, sy) = (450.0 + dx * cos - dy * sin, 450.0 + dx * sin + dy * cos);
            *canvas.get_pixel_checked(sx as u32, sy as u32).unwrap_or(&image::Luma([255]))
        });
        imageops::invert(&mut tilted);
        assert_eq!(read_image(&DynamicImage::ImageLuma8(tilted)).len(), 1);
    }

    #[test]
    fn survives_damaged_exports() {
        for bad in ["", "data=%%%", "data=AAAA", "data=Cv8B", "other=1"] {
            assert!(Collection::default().add(&format!("otpauth-migration://offline?{bad}")).is_err(), "{bad}");
        }
    }
}
