//! Kiln Pro licence keys, checked offline with the public key and nothing else.
//!   KLN1.<base64url(JSON payload)>.<base64url(Ed25519 signature over "KLN1.<payload>")>
//! Payload: { v:1, p:"kiln", k:"pro", id, e:"<masked email>", h:"<email hash>", iat:<unix seconds> }
//! The key lives in the config folder (`kiln licence install`) or in the KILN_LICENSE environment
//! variable, which is the convenient place in CI. Refunded keys are listed by the licence service;
//! that list is cached beside the key, and being offline never stops a good key working.

use base64::Engine as _;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use std::path::PathBuf;

/// The public half of the signing key. The private half is only in the licence service.
pub const PUBLIC_KEY: &str = "Tj3hhbjdM1JRq09ETNmTdB8UfFm7KIyMae2dBrKJbb8";
const PREFIX: &str = "KLN1";
pub const BUY_URL: &str = "https://huckcity.github.io/kiln/pro/";
/// The licence service (refunded-key list). KILN_LICENCE_SERVICE overrides it; an empty value turns it off.
pub const SERVICE_URL: &str = "https://kiln.algd.store";

#[derive(Debug, Clone, PartialEq)]
pub struct Licence {
    pub id: String,
    pub licensed_to: String,
    pub kind: String,
    pub issued: String,
}

/// Strip what email clients and terminals add around a pasted key.
pub fn clean_key(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>'))
        .collect()
}

fn b64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .ok()
}

/// Check a key. Never panics: a bad key gives a reason a person can act on.
pub fn verify(key: &str, public_key: &str, revoked: &[String]) -> Result<Licence, String> {
    let key = clean_key(key);
    let parts: Vec<&str> = key.split('.').collect();
    if parts.len() != 3 || parts[0] != PREFIX {
        return Err("That is not a Kiln licence key. It starts with KLN1.".into());
    }
    let damaged = || "The key is damaged. Copy it again in full.".to_string();
    let payload_bytes = b64(parts[1]).ok_or_else(damaged)?;
    let sig_bytes: [u8; 64] = b64(parts[2])
        .and_then(|b| b.try_into().ok())
        .ok_or_else(damaged)?;
    let pk_bytes: [u8; 32] = b64(public_key)
        .and_then(|b| b.try_into().ok())
        .ok_or("The built-in public key is invalid.")?;
    let vk = VerifyingKey::from_bytes(&pk_bytes)
        .map_err(|_| "The built-in public key is invalid.".to_string())?;
    let signed = format!("{}.{}", parts[0], parts[1]);
    vk.verify(signed.as_bytes(), &Signature::from_bytes(&sig_bytes))
        .map_err(|_| "That key does not check out. Copy it again in full.".to_string())?;
    let p = kiln::json::parse(&String::from_utf8_lossy(&payload_bytes)).map_err(|_| damaged())?;
    let v = p
        .get("v")
        .map(|x| x.to_string_compact())
        .unwrap_or_default();
    if v != "1" || p.str_at("p") != Some("kiln") {
        return Err("That key is for a different product.".into());
    }
    let id = p.str_at("id").unwrap_or("").to_string();
    if revoked.contains(&id) {
        return Err(format!(
            "That key was refunded and no longer works. Buy Kiln Pro again at {BUY_URL}."
        ));
    }
    let iat: i64 = p
        .get("iat")
        .map(|x| x.to_string_compact())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok(Licence {
        id,
        licensed_to: p.str_at("e").unwrap_or("").to_string(),
        kind: p.str_at("k").unwrap_or("pro").to_string(),
        issued: date_of(iat),
    })
}

fn date_of(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn config_dir() -> PathBuf {
    if let Ok(d) = std::env::var("KILN_CONFIG") {
        return PathBuf::from(d);
    }
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(x).join("kiln");
    }
    if let Ok(a) = std::env::var("APPDATA") {
        return PathBuf::from(a).join("kiln");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kiln")
}

fn revoked() -> Vec<String> {
    std::fs::read_to_string(config_dir().join("revoked.json"))
        .ok()
        .and_then(|t| kiln::json::parse(&t).ok())
        .map(|j| {
            kiln::context::list(&j, "revoked")
                .into_iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// The licence in use: KILN_LICENSE first, then the installed key. None when there is none.
pub fn current() -> Option<Result<Licence, String>> {
    let key = match std::env::var("KILN_LICENSE") {
        Ok(k) if !k.trim().is_empty() => k,
        _ => std::fs::read_to_string(config_dir().join("licence.key")).ok()?,
    };
    Some(verify(&key, PUBLIC_KEY, &revoked()))
}

/// Check a pasted key and keep it if it is good. A bad key changes nothing.
pub fn install(key: &str) -> Result<Licence, String> {
    let l = verify(key, PUBLIC_KEY, &revoked())?;
    let dir = config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join("licence.key");
    std::fs::write(&path, clean_key(key) + "\n").map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(l)
}

/// Refresh the refunded-key list from the licence service (KILN_LICENCE_SERVICE, or the default
/// service once it is live). Offline, or any error, keeps the cached list.
pub fn refresh_revoked() {
    let base = std::env::var("KILN_LICENCE_SERVICE").unwrap_or_else(|_| SERVICE_URL.to_string());
    if base.is_empty() {
        return;
    }
    let url = format!("{}/api/licence/revoked", base.trim_end_matches('/'));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(4)))
        .build()
        .into();
    let Ok(mut resp) = agent.get(&url).call() else {
        return;
    };
    let Ok(body) = resp.body_mut().read_to_string() else {
        return;
    };
    if kiln::json::parse(&body)
        .map(|j| j.get("revoked").is_some())
        .unwrap_or(false)
    {
        let dir = config_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("revoked.json"), body);
    }
}

pub fn remove() {
    let _ = std::fs::remove_file(config_dir().join("licence.key"));
}

/// Fail with a helpful message unless Kiln Pro is licensed.
pub fn require_pro(feature: &str) -> Result<Licence, String> {
    // refresh the refunded-key list at most once a week; offline keeps the cached list
    let cached = config_dir().join("revoked.json");
    let stale = std::fs::metadata(&cached)
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map(|e| e.as_secs() > 7 * 86400).unwrap_or(true))
        .unwrap_or(true);
    if stale && current().is_some() {
        refresh_revoked();
    }
    match current() {
        Some(Ok(l)) => Ok(l),
        Some(Err(reason)) => Err(format!("{feature} is part of Kiln Pro, and the licence key isn't valid: {reason}")),
        None => Err(format!(
            "{feature} is part of Kiln Pro. Buy a licence at {BUY_URL}, then run `kiln licence install <key>` (or set KILN_LICENSE in CI)."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn sign(sk: &SigningKey, payload: &str) -> String {
        let p = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload);
        let body = format!("KLN1.{p}");
        let sig = sk.sign(body.as_bytes());
        format!(
            "{body}.{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sig.to_bytes())
        )
    }

    #[test]
    fn keys() {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sk.verifying_key().to_bytes());
        let good = sign(
            &sk,
            r#"{"v":1,"p":"kiln","k":"pro","id":"abc123","e":"j***@a***.com","h":"x","iat":1764460800}"#,
        );
        let l = verify(&format!("  \"{good}\"\n"), &pk, &[]).unwrap();
        assert_eq!(l.id, "abc123");
        assert_eq!(l.issued, "2025-11-30");
        assert!(verify(&good, &pk, &["abc123".into()])
            .unwrap_err()
            .contains("refunded"));
        let other = sign(&sk, r#"{"v":1,"p":"unpane","id":"x","iat":1}"#);
        assert!(verify(&other, &pk, &[])
            .unwrap_err()
            .contains("different product"));
        let mut tampered = good.clone();
        tampered.insert(10, 'A');
        assert!(verify(&tampered, &pk, &[]).is_err());
        assert!(verify("UNP1.a.b", &pk, &[]).unwrap_err().contains("KLN1"));
        // the real public key rejects a key signed by another key
        assert!(verify(&good, PUBLIC_KEY, &[])
            .unwrap_err()
            .contains("does not check out"));
    }
}
