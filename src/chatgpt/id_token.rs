//! Checks who signed in. An ID token counts if the issuer signed it for this registration and this attempt.

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};

/// What this attempt asked for.
pub struct Expected<'a> {
    pub issuer: &'a str,
    pub client_id: &'a str,
    pub nonce: &'a str,
    /// Seconds since 1970.
    pub now: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    pub subject: String,
    /// Helps people to recognize an account. It identifies nobody.
    pub email: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flaw {
    /// Expired or not valid yet. A wrong clock on this computer looks the same.
    Time,
    Other,
}

/// How far the clocks may be apart, in seconds. Many computers are off by more than a few, and the nonce already ties a
/// token to this attempt.
const LEEWAY: u64 = 60;

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    azp: Option<String>,
    exp: u64,
    iat: u64,
    nonce: Option<String>,
    sid: Option<String>,
    email: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Several(Vec<String>),
}

impl Claims {
    /// Whether this issuer names somebody to this client.
    fn are_for(&self, issuer: &str, client_id: &str) -> bool {
        let audience = match &self.aud {
            Audience::One(audience) => std::slice::from_ref(audience),
            Audience::Several(audience) => audience,
        };
        let is_authorized = match &self.azp {
            Some(party) => party == client_id,
            None => audience.len() == 1,
        };
        self.iss == issuer && !self.sub.is_empty() && audience.iter().any(|name| name == client_id) && is_authorized
    }
}

/// Whether a token that came with a renewal is about the same person. The connection to the issuer vouches for it, as
/// OpenID Connect Core 1.0 allows in section 3.1.3.7, so its signature is not checked.
pub fn names(token: &str, issuer: &str, client_id: &str, subject: &str) -> bool {
    let claims = token.split('.').nth(1).and_then(|claims| decode::<Claims>(claims).ok());
    claims.is_some_and(|claims| claims.are_for(issuer, client_id) && claims.sub == subject)
}

/// `keys` is the issuer's published key set.
pub fn verify(token: &str, keys: &[u8], expected: &Expected<'_>) -> Result<Identity, Flaw> {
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
    if header.alg != "RS256" || header.kid.is_empty() || header.crit.is_some() {
        return Err(Flaw::Other);
    }
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| Flaw::Other)?;
    public_key(keys, &header.kid)?
        .verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature)
        .map_err(|_| Flaw::Other)?;

    let claims: Claims = decode(claims)?;
    let nonce = claims.nonce.as_deref().unwrap_or_default();
    let valid = claims.are_for(expected.issuer, expected.client_id)
        && verify_slices_are_equal(nonce.as_bytes(), expected.nonce.as_bytes()).is_ok()
        && claims.sid.as_deref() != Some("");
    if !valid {
        return Err(Flaw::Other);
    }
    if claims.exp.saturating_add(LEEWAY) < expected.now || claims.iat > expected.now.saturating_add(LEEWAY) {
        return Err(Flaw::Time);
    }
    Ok(Identity { subject: claims.sub, email: claims.email.filter(|email| (1..=254).contains(&email.len())) })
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
        let expected = Expected { issuer: "https://issuer.test", client_id: "oaiapp_1", nonce: "n1", now: NOW };
        verify(token, json!({"keys": keys}).to_string().as_bytes(), &expected)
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
        let identity = |email: Option<&str>| Identity { subject: "user-1".into(), email: email.map(str::to_owned) };
        let other = json!({"kty": "EC", "kid": "k0", "crv": "P-256", "x": "AA", "y": "AA"});
        assert_eq!(
            check(&sign(&header(), &claims()), &json!([other, key()])),
            Ok(identity(Some("person@example.com")))
        );
        let several = with(with(claims(), "aud", json!(["other", "oaiapp_1"])), "azp", json!("oaiapp_1"));
        let few = with(with(several, "email", json!(null)), "sid", json!(null));
        assert_eq!(check(&sign(&header(), &few), &json!([key()])), Ok(identity(None)));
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
            let expected = Expected { issuer: "https://issuer.test", client_id: "oaiapp_1", nonce: "n1", now: NOW };
            assert_eq!(verify(&token, keys.as_bytes(), &expected), Err(Flaw::Other));
        }
    }
}
