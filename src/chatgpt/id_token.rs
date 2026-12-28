//! Checks who signed in, and that a renewal is still about them.
//!
//! When somebody signs in, an ID token counts if the issuer signed it for this registration and this attempt. One that
//! comes with a renewal has to agree with that first one (OpenID Connect Core 1.0, section 12.2). Its signature is not
//! checked, because it comes straight from the token address over a connection on which the issuer has proved who it is
//! (section 3.1.3.7). That would take another request each time and could only confirm the same thing. It excuses nothing
//! else.

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize};

/// Whom a token has to come from and be for.
pub struct Expected<'a> {
    pub issuer: &'a str,
    pub client_id: &'a str,
    /// Seconds since 1970.
    pub now: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    pub subject: String,
    /// Helps people to recognize an account. It identifies nobody.
    pub email: Option<String>,
    pub original: Original,
}

/// What a renewal has to repeat, besides the person.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Original {
    issuer: String,
    /// In alphabetical order.
    audience: Vec<String>,
    nonce: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flaw {
    /// Expired or not valid yet. A wrong clock on this computer looks the same.
    Time,
    Other,
}

/// How far the clocks may be apart, in seconds. Many computers are off by more than a few, and the nonce already ties the
/// first token to its attempt.
const LEEWAY: u64 = 60;

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    azp: Option<String>,
    exp: u64,
    iat: u64,
    #[serde(default, deserialize_with = "present")]
    nonce: Option<String>,
    sid: Option<String>,
    email: Option<String>,
}

/// Something that is there has to be a text. Otherwise `null` would look as if it were missing.
fn present<'de, D: Deserializer<'de>>(value: D) -> Result<Option<String>, D::Error> {
    String::deserialize(value).map(Some)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Several(Vec<String>),
}

/// A token before anybody has looked at what it says.
struct Parts<'a> {
    signed: &'a str,
    claims: &'a str,
    key: String,
    signature: Vec<u8>,
}

impl<'a> Parts<'a> {
    fn of(token: &'a str) -> Result<Self, Flaw> {
        #[derive(Deserialize)]
        struct Header {
            alg: String,
            kid: String,
            /// Names extensions that have to be understood. None are.
            crit: Option<IgnoredAny>,
        }
        let (signed, signature) = token.rsplit_once('.').ok_or(Flaw::Other)?;
        let (header, claims) = signed.split_once('.').ok_or(Flaw::Other)?;
        let header: Header = decode(header)?;
        let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| Flaw::Other)?;
        if header.alg != "RS256" || header.kid.is_empty() || header.crit.is_some() || signature.is_empty() {
            return Err(Flaw::Other);
        }
        Ok(Self { signed, claims, key: header.kid, signature })
    }

    /// What it says, if that is about somebody and for this client. This much is the same for every token.
    fn claims(&self, issuer: &str, client_id: &str, now: u64) -> Result<(Claims, Vec<String>), Flaw> {
        let mut claims: Claims = decode(self.claims)?;
        let mut audience = match std::mem::replace(&mut claims.aud, Audience::Several(Vec::new())) {
            Audience::One(audience) => vec![audience],
            Audience::Several(audience) => audience,
        };
        audience.sort_unstable();
        let is_authorized = match &claims.azp {
            Some(party) => party == client_id,
            None => audience.len() == 1,
        };
        let is_named = claims.iss == issuer && !claims.sub.is_empty() && claims.sid.as_deref() != Some("");
        if !is_named || !is_authorized || !audience.iter().any(|name| name == client_id) {
            return Err(Flaw::Other);
        }
        if claims.exp.saturating_add(LEEWAY) < now || claims.iat > now.saturating_add(LEEWAY) {
            return Err(Flaw::Time);
        }
        Ok((claims, audience))
    }
}

/// Checks the token of somebody who has just signed in. `keys` is the issuer's published key set, and `nonce` belongs to
/// this attempt.
pub fn verify(token: &str, keys: &[u8], expected: &Expected<'_>, nonce: &str) -> Result<Identity, Flaw> {
    let parts = Parts::of(token)?;
    public_key(keys, &parts.key)?
        .verify(&RSA_PKCS1_2048_8192_SHA256, parts.signed.as_bytes(), &parts.signature)
        .map_err(|_| Flaw::Other)?;
    let (claims, audience) = parts.claims(expected.issuer, expected.client_id, expected.now)?;
    let nonce = claims.nonce.filter(|given| is_same(given, nonce)).ok_or(Flaw::Other)?;
    Ok(Identity {
        subject: claims.sub,
        email: claims.email.filter(|email| (1..=254).contains(&email.len())),
        original: Original { issuer: claims.iss, audience, nonce },
    })
}

/// Checks a token that came with a renewal: it has to say the same as the first one about the same person.
pub fn confirm(token: &str, expected: &Expected<'_>, subject: &str, original: &Original) -> Result<(), Flaw> {
    let (claims, audience) = Parts::of(token)?.claims(expected.issuer, expected.client_id, expected.now)?;
    // It should not repeat the nonce, but it may.
    let is_same_attempt = claims.nonce.is_none_or(|nonce| is_same(&nonce, &original.nonce));
    let is_same_audience = claims.iss == original.issuer && audience == original.audience;
    (claims.sub == subject && is_same_audience && is_same_attempt).then_some(()).ok_or(Flaw::Other)
}

fn is_same(one: &str, other: &str) -> bool {
    verify_slices_are_equal(one.as_bytes(), other.as_bytes()).is_ok()
}

fn decode<T: DeserializeOwned>(part: &str) -> Result<T, Flaw> {
    let json = URL_SAFE_NO_PAD.decode(part).map_err(|_| Flaw::Other)?;
    serde_json::from_slice(&json).map_err(|_| Flaw::Other)
}

/// The one key with this name, if it is an RSA key for signatures.
fn public_key(keys: &[u8], name: &str) -> Result<RsaPublicKeyComponents<Vec<u8>>, Flaw> {
    #[derive(Deserialize)]
    struct Keys {
        keys: Vec<Key>,
    }
    #[derive(Deserialize)]
    struct Key {
        kid: Option<String>,
        kty: Option<String>,
        alg: Option<String>,
        #[serde(rename = "use")]
        purpose: Option<String>,
        n: Option<String>,
        e: Option<String>,
    }
    let Keys { keys } = serde_json::from_slice(keys).map_err(|_| Flaw::Other)?;
    let mut named = keys.into_iter().filter(|key| key.kid.as_deref() == Some(name));
    let (Some(key), None) = (named.next(), named.next()) else { return Err(Flaw::Other) };
    let usable = key.kty.as_deref() == Some("RSA")
        && key.alg.is_none_or(|algorithm| algorithm == "RS256")
        && key.purpose.is_none_or(|purpose| purpose == "sig");
    let number = |text: Option<String>| URL_SAFE_NO_PAD.decode(text?).ok();
    match (number(key.n), number(key.e)) {
        // The library refuses a modulus or exponent that is too weak.
        (Some(n), Some(e)) if usable => Ok(RsaPublicKeyComponents { n, e }),
        _ => Err(Flaw::Other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use serde_json::{Value, json};
    use std::sync::LazyLock;

    static KEY: LazyLock<KeyPair> = LazyLock::new(|| KeyPair::generate(KeySize::Rsa2048).unwrap());
    const NOW: u64 = 1_790_000_000;
    const EXPECTED: Expected<'_> = Expected { issuer: "https://issuer.test", client_id: "oaiapp_1", now: NOW };

    fn encode(bytes: impl AsRef<[u8]>) -> String {
        URL_SAFE_NO_PAD.encode(bytes)
    }

    fn sign(header: &Value, claims: &Value) -> String {
        let signed = format!("{}.{}", encode(header.to_string()), encode(claims.to_string()));
        let mut signature = vec![0; KEY.public_modulus_len()];
        KEY.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut signature).unwrap();
        format!("{signed}.{}", encode(signature))
    }

    fn header() -> Value {
        json!({"alg": "RS256", "kid": "k1", "typ": "JWT"})
    }

    fn claims() -> Value {
        json!({"iss": "https://issuer.test", "sub": "user-1", "aud": "oaiapp_1", "nonce": "n1", "sid": "s1",
            "iat": NOW, "exp": NOW + 3600, "email": "person@example.com"})
    }

    /// The public half of [`KEY`]. A 2048-bit key has a fixed layout in DER.
    fn key() -> Value {
        json!({"kty": "RSA", "kid": "k1", "alg": "RS256", "use": "sig", "e": "AQAB",
            "n": encode(&KEY.public_key().as_ref()[9..265])})
    }

    fn check(token: &str, keys: &Value) -> Result<Identity, Flaw> {
        verify(token, json!({"keys": keys}).to_string().as_bytes(), &EXPECTED, "n1")
    }

    fn with(mut value: Value, field: &str, new: Value) -> Value {
        match new {
            Value::Null => drop(value.as_object_mut().unwrap().remove(field)),
            new => value[field] = new,
        }
        value
    }

    #[test]
    fn a_token_for_this_attempt_names_its_person() {
        let original = |audience: &[&str]| Original {
            issuer: "https://issuer.test".into(),
            audience: audience.iter().map(|name| (*name).to_owned()).collect(),
            nonce: "n1".into(),
        };
        let identity = |email: Option<&str>| Identity {
            subject: "user-1".into(),
            email: email.map(str::to_owned),
            original: original(&["oaiapp_1"]),
        };
        let other = json!({"kty": "EC", "kid": "k0", "crv": "P-256", "x": "AA", "y": "AA"});
        assert_eq!(
            check(&sign(&header(), &claims()), &json!([other, key()])),
            Ok(identity(Some("person@example.com")))
        );
        let several = with(with(claims(), "aud", json!(["other", "oaiapp_1"])), "azp", json!("oaiapp_1"));
        let few = with(with(several, "email", json!(null)), "sid", json!(null));
        let shared = Identity { original: original(&["oaiapp_1", "other"]), ..identity(None) };
        assert_eq!(check(&sign(&header(), &few), &json!([key()])), Ok(shared));
        // Small differences between clocks do not matter, and neither do fields a key leaves out.
        let edge = with(with(claims(), "iat", json!(NOW + 60)), "exp", json!(NOW - 60));
        let bare = with(with(key(), "alg", json!(null)), "use", json!(null));
        assert_eq!(check(&sign(&header(), &edge), &json!([bare])), Ok(identity(Some("person@example.com"))));
    }

    #[test]
    fn a_token_for_anything_else_is_refused() {
        for (field, value) in [
            ("iss", json!("https://issuer.test/")),
            ("iss", json!(null)),
            ("sub", json!("")),
            ("sub", json!(null)),
            ("aud", json!("oaiapp_2")),
            ("aud", json!([])),
            ("aud", json!(["oaiapp_1", "other"])),
            ("aud", json!(null)),
            ("azp", json!("oaiapp_2")),
            ("nonce", json!("n2")),
            ("nonce", json!("")),
            ("nonce", json!(null)),
            ("sid", json!("")),
            ("exp", json!(null)),
            ("exp", json!("never")),
            ("iat", json!(null)),
        ] {
            let token = sign(&header(), &with(claims(), field, value.clone()));
            assert_eq!(check(&token, &json!([key()])), Err(Flaw::Other), "{field} {value}");
        }
        for (field, value) in [("exp", NOW - 61), ("iat", NOW + 61)] {
            let token = sign(&header(), &with(claims(), field, json!(value)));
            assert_eq!(check(&token, &json!([key()])), Err(Flaw::Time), "{field}");
        }
    }

    #[test]
    fn a_renewal_has_to_say_the_same_at_about_the_same_time() {
        let original = check(&sign(&header(), &claims()), &json!([key()])).unwrap().original;
        let confirm =
            |claims: &Value, original: &Original| confirm(&sign(&header(), claims), &EXPECTED, "user-1", original);
        for (field, value) in [
            ("nonce", json!("n1")),
            ("nonce", json!(null)),
            ("aud", json!(["oaiapp_1"])),
            ("exp", json!(NOW - 60)),
            ("iat", json!(NOW + 60)),
        ] {
            assert_eq!(confirm(&with(claims(), field, value.clone()), &original), Ok(()), "{field} {value}");
        }
        for (field, value, flaw) in [
            ("nonce", json!(""), Flaw::Other),
            ("nonce", json!("n2"), Flaw::Other),
            ("sub", json!("user-2"), Flaw::Other),
            ("aud", json!("other"), Flaw::Other),
            ("exp", json!(NOW - 61), Flaw::Time),
            ("iat", json!(NOW + 61), Flaw::Time),
        ] {
            assert_eq!(confirm(&with(claims(), field, value.clone()), &original), Err(flaw), "{field} {value}");
        }
        // The issuer that this build uses is not enough. It has to be the one from back then.
        let elsewhere = Original { issuer: "https://other.test".into(), ..original };
        assert_eq!(confirm(&claims(), &elsewhere), Err(Flaw::Other));
    }

    #[test]
    fn only_the_issuers_own_key_can_sign() {
        for (field, value) in [
            ("alg", json!("none")),
            ("alg", json!("HS256")),
            ("alg", json!("RS512")),
            ("alg", json!(null)),
            ("kid", json!("k2")),
            ("kid", json!("")),
            ("kid", json!(null)),
            ("crit", json!(["exp"])),
        ] {
            let token = sign(&with(header(), field, value.clone()), &claims());
            assert_eq!(check(&token, &json!([key()])), Err(Flaw::Other), "{field} {value}");
        }
        let token = sign(&header(), &claims());
        for (field, value) in [
            ("kty", json!("EC")),
            ("alg", json!("RS512")),
            ("use", json!("enc")),
            ("kid", json!(null)),
            ("n", json!(encode([0xc5; 128]))),
            ("n", json!("")),
            ("n", json!(null)),
            ("e", json!("Ag")),
            ("e", json!("AQ")),
            ("e", json!("")),
        ] {
            assert_eq!(check(&token, &json!([with(key(), field, value.clone())])), Err(Flaw::Other), "{field} {value}");
        }
        assert_eq!(check(&token, &json!([key(), key()])), Err(Flaw::Other), "two keys with one name");
        // With the exponent 1 a signature is the padded hash itself, which anybody can write down.
        let signed = token.rsplit_once('.').unwrap().0;
        let hash = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, signed.as_bytes());
        let kind = b"\x30\x31\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01\x05\x00\x04\x20";
        let padded = [&[0, 1][..], &[0xff; 202], &[0], kind, hash.as_ref()].concat();
        assert_eq!(padded.len(), KEY.public_modulus_len());
        let forged = format!("{signed}.{}", encode(padded));
        assert_eq!(check(&forged, &json!([with(key(), "e", json!("AQ"))])), Err(Flaw::Other), "exponent 1");
        assert_eq!(check(&token, &json!([])), Err(Flaw::Other));
    }

    #[test]
    fn a_changed_token_is_worthless() {
        let token = sign(&header(), &claims());
        let parts: Vec<&str> = token.split('.').collect();
        let forged = encode(with(claims(), "sub", json!("user-2")).to_string());
        for changed in [
            format!("{}.{forged}.{}", parts[0], parts[2]),
            format!("{}.{}.", parts[0], parts[1]),
            format!("{}.{}", parts[0], parts[1]),
            format!("{token}."),
            format!("{token}.x"),
            token.replace('.', " "),
            String::new(),
            "é.é.é".into(),
        ] {
            assert_eq!(check(&changed, &json!([key()])), Err(Flaw::Other), "{changed}");
        }
        for keys in ["", "{}", "[]", r#"{"keys":1}"#] {
            assert_eq!(verify(&token, keys.as_bytes(), &EXPECTED, "n1"), Err(Flaw::Other));
        }
    }
}
