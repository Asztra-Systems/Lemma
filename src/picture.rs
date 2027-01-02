//! Pictures of pages that a model has asked to see. They belong to the result of a call, and a request has only the latest
//! of them.

use aws_lc_rs::digest::{SHA256, digest};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::Value;

use crate::compute::hex;
use crate::engine::Item;

/// How long one can be as Base64. With everything else it still fits into one line of the protocol.
pub const LONGEST: usize = 720 * 1024;
/// No side is longer. Providers make larger ones smaller anyway.
const WIDEST: u32 = 4096;
/// The most of them in one request, and how many leave at once. If each new one sent the oldest away, no request could begin
/// like the one before, and a provider could keep nothing of it.
pub const MOST: usize = 8;
const STEP: usize = 4;

/// What a model reads in place of one.
pub const LEFT_OUT: &str = "(The picture that belongs here is not shown any more, or this model cannot see it. Say nothing \
    about what it shows unless you have said it before, or look again.)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Png,
    Jpeg,
}

impl Media {
    pub fn word(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }

    pub fn named(word: &str) -> Option<Self> {
        [Self::Png, Self::Jpeg].into_iter().find(|media| media.word() == word)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub media: Media,
    pub width: u32,
    pub height: u32,
    /// SHA-256, in hexadecimal.
    pub hash: String,
    /// As Base64. Empty if it is too old to be shown again.
    pub data: String,
}

/// What it shows is nobody's business.
impl std::fmt::Debug for Picture {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "Picture({}, {} x {})", self.media.word(), self.width, self.height)
    }
}

impl Picture {
    /// Takes one from a host if it is exactly what the host says it is.
    pub fn read(image: &Value, width: u64, height: u64) -> Option<Self> {
        let text = |name: &str| image.get(name)?.as_str();
        let media = Media::named(text("media")?)?;
        let data = text("data").filter(|data| data.len() <= LONGEST)?;
        let bytes = BASE64_STANDARD.decode(data).ok()?;
        let (hash, size) = (hex(digest(&SHA256, &bytes).as_ref()), (width.try_into().ok()?, height.try_into().ok()?));
        let is_it = image.get("bytes")?.as_u64() == Some(bytes.len() as u64)
            && text("sha256")?.eq_ignore_ascii_case(&hash)
            && measure(media, &bytes) == Some(size);
        is_it.then(|| Self { media, width: size.0, height: size.1, hash, data: data.to_owned() })
    }

    /// One that was kept, if it is still the same.
    pub fn kept(media: Media, (width, height): (u32, u32), hash: String, bytes: &[u8]) -> Option<Self> {
        let is_it = hex(digest(&SHA256, bytes).as_ref()) == hash;
        is_it.then(|| Self { media, width, height, hash, data: BASE64_STANDARD.encode(bytes) })
    }

    pub fn bytes(&self) -> Vec<u8> {
        BASE64_STANDARD.decode(&self.data).unwrap_or_default()
    }

    /// The most tokens that it can be. OpenAI counts squares of 32 dots and takes up to 1.62 times as many tokens, and
    /// Anthropic takes one for every 750 dots. Both stop somewhere, but not for every model at the same number.
    pub fn tokens(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height) / 600 + 300
    }

    pub fn url(&self) -> String {
        format!("data:{};base64,{}", self.media.word(), self.data)
    }
}

/// How large a picture is, by its own first bytes.
fn measure(media: Media, bytes: &[u8]) -> Option<(u32, u32)> {
    let size = match media {
        Media::Png => {
            let head = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")?;
            let side = |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
            (side(0)?, side(4)?)
        }
        Media::Jpeg => {
            let mut rest = bytes.strip_prefix(b"\xff\xd8")?;
            loop {
                let [0xff, kind, high, low, ..] = *rest else { return None };
                let long = usize::from(u16::from_be_bytes([high, low]));
                // All the ways in which one can be packed, and the two numbers in between that say something else.
                if matches!(kind, 0xc0..=0xcf) && !matches!(kind, 0xc4 | 0xc8 | 0xcc) {
                    let side = |at: usize| Some(u32::from(u16::from_be_bytes(rest.get(at..at + 2)?.try_into().ok()?)));
                    break (side(7)?, side(5)?);
                }
                // What comes after this is the picture itself.
                if kind == 0xda {
                    return None;
                }
                rest = rest.get(2 + long..)?;
            }
        }
    };
    let is_usual = |side: u32| (1..=WIDEST).contains(&side);
    (is_usual(size.0) && is_usual(size.1)).then_some(size)
}

/// The place of the first picture that a request with these items still shows. Everything before it only has its words.
pub fn first_shown(items: &[Item]) -> usize {
    let places = items.iter().enumerate().filter(|(_, item)| matches!(item, Item::Result { picture: Some(_), .. }));
    let places: Vec<usize> = places.map(|(place, _)| place).collect();
    let gone = places.len().saturating_sub(MOST).next_multiple_of(STEP);
    places.get(gone).copied().unwrap_or(items.len())
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    /// A picture of this size as far as anybody here looks.
    pub fn png(width: u32, height: u32) -> Vec<u8> {
        let head = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        [&head[..], &width.to_be_bytes(), &height.to_be_bytes(), b"\x08\x02\0\0\0"].concat()
    }

    pub fn told(media: &str, bytes: &[u8]) -> Value {
        json!({"media": media, "sha256": hex(digest(&SHA256, bytes).as_ref()), "bytes": bytes.len(),
            "data": BASE64_STANDARD.encode(bytes)})
    }

    #[test]
    fn a_picture_is_what_it_says_or_nobody_takes_it() {
        let jpeg = b"\xff\xd8\xff\xe0\0\x04ab\xff\xc2\0\x0b\x08\0\x14\0\x1e\x01\0\0\0\xff\xda";
        for (media, bytes, size) in [("image/png", png(30, 20), (30, 20)), ("image/jpeg", jpeg.to_vec(), (30, 20))] {
            let good = told(media, &bytes);
            let picture = Picture::read(&good, size.0, size.1).unwrap();
            assert_eq!((picture.bytes(), picture.width, picture.height), (bytes.clone(), 30, 20));
            assert_eq!(Picture::kept(picture.media, (30, 20), picture.hash.clone(), &bytes), Some(picture.clone()));
            assert_eq!(Picture::kept(picture.media, (30, 20), picture.hash.clone(), b"other"), None);
            assert!(!format!("{picture:?}").contains(&picture.data));
            assert_eq!(Picture::read(&good, 20, 30), None, "another size");
            let other = if media == "image/png" { "image/jpeg" } else { "image/png" };
            for (name, wrong) in [
                ("media", json!(other)),
                ("media", json!("image/gif")),
                ("sha256", json!("0".repeat(64))),
                ("bytes", json!(bytes.len() + 1)),
                ("data", json!("no base64")),
                ("data", Value::Null),
            ] {
                let mut bad = good.clone();
                bad[name] = wrong;
                assert_eq!(Picture::read(&bad, size.0, size.1), None, "{name} {}", bad[name]);
            }
            assert_eq!(Picture::read(&told(media, &bytes[..12]), 30, 20), None, "cut off");
        }
        assert_eq!(Picture::read(&told("image/png", &png(5000, 20)), 5000, 20), None, "too wide");
        assert_eq!(Picture::read(&told("image/png", &png(0, 20)), 0, 20), None);
        let mut long = png(30, 20);
        long.resize(LONGEST / 4 * 3, 0);
        assert!(Picture::read(&told("image/png", &long), 30, 20).is_some());
        long.push(0);
        assert_eq!(Picture::read(&told("image/png", &long), 30, 20), None, "too long");
    }

    #[test]
    fn the_latest_pictures_stay_and_the_others_leave_a_few_at_a_time() {
        let picture = Arc::new(Picture::read(&told("image/png", &png(3, 2)), 3, 2).unwrap());
        let result = |number: usize, has_picture: bool| Item::Result {
            call: number.to_string(),
            output: String::new(),
            failed: false,
            picture: has_picture.then(|| picture.clone()),
        };
        for (all, gone) in [(0, 0), (1, 0), (8, 0), (9, 4), (12, 4), (13, 8), (16, 8), (17, 12)] {
            let items: Vec<Item> = (0..2 * all).map(|number| result(number, number % 2 == 1)).collect();
            assert_eq!(first_shown(&items), if all == 0 { 0 } else { 2 * gone + 1 }, "{all}");
        }
    }
}
