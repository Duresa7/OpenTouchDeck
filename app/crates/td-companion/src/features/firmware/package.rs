use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use td_link::bundle::Bundle;

pub(super) const RELEASE_KEY: &str = include_str!("../../../../td-updater/updater.pub");
const HEADER: &[u8] = b"TD-FIRMWARE-SIGNED-1\n";
const KIND: &str = "kind:firmware\tversion:";

/// Checks a release signature before opening the ZIP. Caller-supplied unsigned
/// bytes are accepted only when the caller is loading a local build's own bundle.
pub(super) fn load(bytes: &[u8], key: &str, require_signature: bool) -> Result<Bundle, String> {
    if !require_signature && bytes.starts_with(b"PK\x03\x04") {
        return Bundle::parse(bytes);
    }
    let (length, rest) = bytes
        .strip_prefix(HEADER)
        .and_then(|bytes| bytes.split_first_chunk::<2>())
        .ok_or("missing Firmware signature")?;
    let length = usize::from(u16::from_le_bytes(*length));
    let (text, payload) = rest
        .split_at_checked(length)
        .ok_or("incomplete Firmware signature")?;
    let text = std::str::from_utf8(text).map_err(|_| "invalid Firmware signature text")?;
    let signature = Signature::decode(text).map_err(|_| "invalid Firmware signature")?;
    let raw_key = STANDARD
        .decode(key.trim())
        .map_err(|_| "invalid Firmware public key")?;
    let key = PublicKey::decode(std::str::from_utf8(&raw_key).map_err(|_| "invalid Firmware key")?)
        .map_err(|_| "invalid Firmware public key")?;
    key.verify(payload, &signature, false)
        .map_err(|_| "Firmware signature does not verify")?;
    let version = signature
        .trusted_comment()
        .strip_prefix(KIND)
        .ok_or("signature is for another artifact")?;
    let bundle = Bundle::parse(payload)?;
    if version != bundle.manifest.version {
        return Err("signed version does not match the Firmware manifest".into());
    }
    Ok(bundle)
}
