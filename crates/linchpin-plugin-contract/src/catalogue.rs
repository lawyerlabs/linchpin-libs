//! Catalogue signature verification. The caller supplies the trusted catalogue key.

use ring::signature::{ED25519, UnparsedPublicKey};

/// Domain separator for version 1, independent from firm release signatures.
pub const SIGNATURE_DOMAIN: &[u8] = b"linchpin-plugin-catalogue-v1\0";

/// Verify the exact UTF-8 catalogue bytes before handing them to a reader.
/// A valid catalogue entry does not give a plugin deployment approval.
pub fn verify_catalogue(body: &[u8], signature: &[u8; 64], public_key: &[u8; 32]) -> bool {
    verify_ed25519(SIGNATURE_DOMAIN, body, signature, public_key)
}

pub(crate) fn verify_ed25519(
    domain: &[u8],
    body: &[u8],
    signature: &[u8; 64],
    public_key: &[u8; 32],
) -> bool {
    let signed = [domain, body].concat();
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(&signed, signature)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn binds_the_catalogue_domain_and_original_bytes() {
        let signer = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
        let key = signer.public_key().as_ref().try_into().unwrap();
        let body = b"{\"entries\":[]}";
        let unscoped = signer.sign(body);
        let scoped = signer.sign(&[SIGNATURE_DOMAIN, body].concat());
        assert!(verify_catalogue(
            body,
            scoped.as_ref().try_into().unwrap(),
            key
        ));
        assert!(!verify_catalogue(
            body,
            unscoped.as_ref().try_into().unwrap(),
            key
        ));
        assert!(!verify_catalogue(
            b"{\"entries\":[]} ",
            scoped.as_ref().try_into().unwrap(),
            key
        ));
    }
}
