//! rustls's cryptography in pure Rust: RustCrypto's provider (`rustls-rustcrypto`) in place of
//! ring, with the two checks ring makes that it leaves out. RSA signatures need a key of at least
//! 2048 bits (rsa's own floor is 1024; webpki with ring, Arke's provider before, refuses those
//! keys), and an X25519 exchange that comes out all zeros (a peer's low-order point) fails, as
//! RFC 8446 §7.4.2 asks.

use std::sync::{Arc, LazyLock};

use rustls::crypto::{
    ActiveKeyExchange, CryptoProvider, SharedSecret, SupportedKxGroup, WebPkiSupportedAlgorithms,
};
use rustls::pki_types::{AlgorithmIdentifier, InvalidSignature, SignatureVerificationAlgorithm};
use rustls::{NamedGroup, PeerMisbehaved, SignatureScheme};

/// The smallest RSA modulus a signature is checked with, in bytes: 2048 bits.
const MIN_RSA_BYTES: usize = 256;

/// The provider every agent uses: one instance, as ureq pools connections by provider.
pub(crate) fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: LazyLock<Arc<CryptoProvider>> = LazyLock::new(|| Arc::new(build()));
    PROVIDER.clone()
}

fn build() -> CryptoProvider {
    let base = rustls_rustcrypto::provider();
    let algorithms = base.signature_verification_algorithms;
    let all = algorithms
        .all
        .iter()
        .map(|alg| checked(*alg))
        .collect::<Vec<_>>();
    let mapping = algorithms
        .mapping
        .iter()
        .map(|(scheme, algs)| -> (SignatureScheme, &'static [_]) {
            (
                *scheme,
                Vec::leak(algs.iter().map(|alg| checked(*alg)).collect()),
            )
        })
        .collect::<Vec<_>>();
    let kx_groups = base
        .kx_groups
        .iter()
        .map(|group| -> &'static dyn SupportedKxGroup {
            if group.name() == NamedGroup::X25519 {
                Box::leak(Box::new(NonZeroKx(*group)))
            } else {
                *group
            }
        })
        .collect();
    CryptoProvider {
        kx_groups,
        signature_verification_algorithms: WebPkiSupportedAlgorithms {
            all: Vec::leak(all),
            mapping: Vec::leak(mapping),
        },
        ..base
    }
}

/// `alg`, behind the key size check when it is RSA. Called once per algorithm, for the provider
/// built once per process: the wrappers it leaks are a few bytes each.
fn checked(
    alg: &'static dyn SignatureVerificationAlgorithm,
) -> &'static dyn SignatureVerificationAlgorithm {
    if alg.public_key_alg_id() == rustls::pki_types::alg_id::RSA_ENCRYPTION {
        Box::leak(Box::new(MinSizeRsa(alg)))
    } else {
        alg
    }
}

#[derive(Debug)]
struct MinSizeRsa(&'static dyn SignatureVerificationAlgorithm);

impl SignatureVerificationAlgorithm for MinSizeRsa {
    fn verify_signature(
        &self,
        public_key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        if rsa_modulus_len(public_key).is_none_or(|len| len < MIN_RSA_BYTES) {
            return Err(InvalidSignature);
        }
        self.0.verify_signature(public_key, message, signature)
    }

    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        self.0.public_key_alg_id()
    }

    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        self.0.signature_alg_id()
    }

    fn fips(&self) -> bool {
        false
    }
}

/// The length in bytes, without leading zeros, of the modulus of a PKCS#1 `RSAPublicKey`
/// (`SEQUENCE { INTEGER n, INTEGER e }`, DER).
fn rsa_modulus_len(der: &[u8]) -> Option<usize> {
    let (tag, body, _) = der_item(der)?;
    if tag != 0x30 {
        return None;
    }
    let (tag, n, _) = der_item(body)?;
    if tag != 0x02 {
        return None;
    }
    Some(n.len() - n.iter().take_while(|byte| **byte == 0).count())
}

/// The first DER item of `der`: its tag, its contents and what follows it.
fn der_item(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = der.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 || rest.len() < count {
            return None;
        }
        let (bytes, rest) = rest.split_at(count);
        let len = bytes
            .iter()
            .fold(0usize, |len, byte| (len << 8) | usize::from(*byte));
        (len, rest)
    };
    (rest.len() >= len).then(|| (tag, &rest[..len], &rest[len..]))
}

/// A key exchange group whose shared secret may not be all zeros.
#[derive(Debug)]
struct NonZeroKx(&'static dyn SupportedKxGroup);

impl SupportedKxGroup for NonZeroKx {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, rustls::Error> {
        Ok(Box::new(NonZeroExchange(self.0.start()?)))
    }

    fn name(&self) -> NamedGroup {
        self.0.name()
    }
}

struct NonZeroExchange(Box<dyn ActiveKeyExchange>);

impl ActiveKeyExchange for NonZeroExchange {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, rustls::Error> {
        let secret = self.0.complete(peer)?;
        if secret.secret_bytes().iter().fold(0, |acc, byte| acc | byte) == 0 {
            return Err(PeerMisbehaved::InvalidKeyShare.into());
        }
        Ok(secret)
    }

    fn pub_key(&self) -> &[u8] {
        self.0.pub_key()
    }

    fn group(&self) -> NamedGroup {
        self.0.group()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RSA PKCS#1 SHA-256 signatures of `arke` and their keys (`RSAPublicKey`, DER), made with
    /// OpenSSL.
    const RSA_1024: (&[u8], &[u8]) = (
        include_bytes!("tls_tests/rsa1024.der"),
        include_bytes!("tls_tests/rsa1024.sig"),
    );
    const RSA_2048: (&[u8], &[u8]) = (
        include_bytes!("tls_tests/rsa2048.der"),
        include_bytes!("tls_tests/rsa2048.sig"),
    );

    fn pkcs1_sha256(provider: &CryptoProvider) -> &'static dyn SignatureVerificationAlgorithm {
        let (_, algs) = provider
            .signature_verification_algorithms
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == SignatureScheme::RSA_PKCS1_SHA256)
            .unwrap();
        algs[0]
    }

    #[test]
    fn reads_the_modulus_length() {
        assert_eq!(rsa_modulus_len(RSA_1024.0), Some(128));
        assert_eq!(rsa_modulus_len(RSA_2048.0), Some(256));
        assert_eq!(rsa_modulus_len(&[0x30, 0x03, 0x02, 0x01]), None);
        assert_eq!(rsa_modulus_len(&[]), None);
    }

    #[test]
    fn refuses_small_rsa_keys() {
        let checked = pkcs1_sha256(&provider());
        let plain = pkcs1_sha256(&rustls_rustcrypto::provider());
        let ((key_1024, sig_1024), (key_2048, sig_2048)) = (RSA_1024, RSA_2048);
        // RustCrypto alone takes the 1024-bit signature; Arke's provider doesn't.
        assert!(plain.verify_signature(key_1024, b"arke", sig_1024).is_ok());
        assert!(
            checked
                .verify_signature(key_1024, b"arke", sig_1024)
                .is_err()
        );
        assert!(
            checked
                .verify_signature(key_2048, b"arke", sig_2048)
                .is_ok()
        );
        assert!(
            checked
                .verify_signature(key_2048, b"arkE", sig_2048)
                .is_err()
        );
        // Every RSA algorithm is wrapped, the mapping's included.
        let provider = provider();
        let algorithms = &provider.signature_verification_algorithms;
        let all = algorithms
            .all
            .iter()
            .chain(algorithms.mapping.iter().flat_map(|(_, a)| *a));
        for alg in all {
            if alg.public_key_alg_id() == rustls::pki_types::alg_id::RSA_ENCRYPTION {
                assert!(alg.verify_signature(key_1024, b"arke", sig_1024).is_err());
            }
        }
    }

    #[test]
    fn refuses_an_all_zero_x25519_secret() {
        let provider = provider();
        let group = provider
            .kx_groups
            .iter()
            .find(|group| group.name() == NamedGroup::X25519)
            .unwrap();
        // The point 0 is of small order: any secret key gives a shared secret of zeros.
        assert!(group.start().unwrap().complete(&[0; 32]).is_err());
        let peer = group.start().unwrap();
        assert!(group.start().unwrap().complete(peer.pub_key()).is_ok());
    }
}
