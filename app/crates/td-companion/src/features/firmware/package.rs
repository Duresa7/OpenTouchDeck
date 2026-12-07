use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use td_link::bundle::{Bundle, SignedBundleParts};

pub(super) const RELEASE_KEY: &str = include_str!("../../../../td-updater/updater.pub");
const KIND: &str = "kind:firmware\tversion:";

pub(super) fn is_unsigned_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// Checks a release signature before opening the ZIP. Callers can also allow a plain ZIP.
pub(super) fn load(bytes: &[u8], key: &str, require_signature: bool) -> Result<Bundle, String> {
    if !require_signature && is_unsigned_zip(bytes) {
        return Bundle::parse(bytes);
    }
    let parts = SignedBundleParts::split(bytes)?.ok_or("missing Firmware signature")?;
    let text =
        std::str::from_utf8(parts.signature).map_err(|_| "invalid Firmware signature text")?;
    let signature = Signature::decode(text).map_err(|_| "invalid Firmware signature")?;
    let raw_key = STANDARD
        .decode(key.trim())
        .map_err(|_| "invalid Firmware public key")?;
    let key = PublicKey::decode(std::str::from_utf8(&raw_key).map_err(|_| "invalid Firmware key")?)
        .map_err(|_| "invalid Firmware public key")?;
    key.verify(parts.payload, &signature, false)
        .map_err(|_| "Firmware signature does not verify")?;
    let version = signature
        .trusted_comment()
        .strip_prefix(KIND)
        .ok_or("signature is for another artifact")?;
    let bundle = Bundle::parse(parts.payload)?;
    if version != bundle.manifest.version {
        return Err("signed version does not match the Firmware manifest".into());
    }
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::super::{SIGNED_TEST_BUNDLE, TEST_BUNDLE, TEST_KEY};
    use super::*;
    use td_link::bundle::SIGNED_HEADER;

    fn with_signature(text: &[u8]) -> Vec<u8> {
        let length = u16::try_from(text.len()).unwrap().to_le_bytes();
        [SIGNED_HEADER, &length, text, TEST_BUNDLE].concat()
    }

    #[test]
    fn unsigned_zip_is_rejected_when_signatures_are_required() {
        assert!(load(TEST_BUNDLE, TEST_KEY, false).is_ok());
        assert_eq!(
            load(TEST_BUNDLE, TEST_KEY, true).err().as_deref(),
            Some("missing Firmware signature")
        );
    }

    #[test]
    fn legacy_signature_is_rejected() {
        // The fixture key signed the raw ZIP bytes with Ed, rather than the BLAKE2b digest with ED.
        let text = concat!(
            "untrusted comment: test-only legacy firmware signature\n",
            "RWQ1aPVEQCv4QZQe5kR5GSR4yFHLAqo9XvHX4CyWT06ag4uu5g8AKRduOj+t+mc989evgE26JZ0WoJUbJbOAB3K7dNnrvRwzEQs=\n",
            "trusted comment: kind:firmware\tversion:test-only\n",
            "MaH67XPFcTMfLNUv/MKzKizQzCnixTiCpIKGfgH+87zt/gJh6KtYIJS7tqc9XZk+sBvhG//SddDtaefOaRN4Ag==\n",
        );
        assert_eq!(
            load(&with_signature(text.as_bytes()), TEST_KEY, true)
                .err()
                .as_deref(),
            Some("Firmware signature does not verify")
        );
        // The same text is a real legacy signature, so the refusal comes from the prehash rule.
        let raw_key = STANDARD.decode(TEST_KEY.trim()).unwrap();
        let key = PublicKey::decode(std::str::from_utf8(&raw_key).unwrap()).unwrap();
        let signature = Signature::decode(text).unwrap();
        assert!(key.verify(TEST_BUNDLE, &signature, true).is_ok());
    }

    #[test]
    fn signature_length_cannot_extend_past_end_of_file() {
        let bytes = [SIGNED_HEADER, &[5, 0], b"four"].concat();
        assert_eq!(
            load(&bytes, TEST_KEY, true).err().as_deref(),
            Some("incomplete Firmware signature")
        );
    }

    #[test]
    fn signature_header_requires_length_bytes() {
        assert_eq!(
            load(SIGNED_HEADER, TEST_KEY, true).err().as_deref(),
            Some("missing Firmware signature")
        );
    }

    #[test]
    fn signature_text_requires_utf8() {
        let mut bytes = SIGNED_TEST_BUNDLE.to_vec();
        // Corrupt the untrusted comment without changing either signature or the ZIP.
        bytes[SIGNED_HEADER.len() + 2 + b"untrusted comment: ".len()] = 0xff;
        assert_eq!(
            load(&bytes, TEST_KEY, true).err().as_deref(),
            Some("invalid Firmware signature text")
        );
    }

    #[test]
    fn valid_signature_from_another_key_is_rejected() {
        assert_eq!(
            load(SIGNED_TEST_BUNDLE, RELEASE_KEY, true).err().as_deref(),
            Some("Firmware signature does not verify")
        );
    }

    #[test]
    fn valid_signature_opens_the_original_zip() {
        let bundle = load(SIGNED_TEST_BUNDLE, TEST_KEY, true).unwrap();
        let unsigned = Bundle::parse(TEST_BUNDLE).unwrap();
        assert_eq!(bundle.manifest.version, unsigned.manifest.version);
        assert_eq!(bundle.app(), unsigned.app());
    }
}
