//! Signing in with an RSA key file (#1030).
//!
//! The key is signed with through the `rsa` crate 0.10, whose constant-time arithmetic
//! (crypto-bigint) fixes the timing leak of earlier versions (RUSTSEC-2023-0071). SHA-2
//! signatures only, with keys of 2048 bits or more: what OpenSSH servers have taken since 7.2,
//! and all they take by default since 8.8.

use base64::Engine as _;
use rsa::pkcs1::DecodeRsaPrivateKey as _;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey as _;
use rsa::sha2;
use rsa::signature::{SignatureEncoding as _, Signer as _};
use rsa::traits::PublicKeyParts as _;
use russh::keys::agent::AgentIdentity;
use russh::keys::ssh_key::private::{KeypairData, RsaKeypair};
use russh::keys::ssh_key::public::{KeyData, RsaPublicKey};
use russh::keys::ssh_key::{PrivateKey, PublicKey};
use russh::keys::{Algorithm, HashAlg};

use crate::error::RemoteError;

/// The smallest modulus signed with, in bytes: 2048 bits.
const MIN_MODULUS: usize = 256;

/// An RSA private key, ready to sign.
pub(crate) struct RsaKey {
    key: rsa::PrivateKey,
    public: PublicKey,
}

fn bad(reason: impl std::fmt::Display) -> RemoteError {
    RemoteError::BadKey(format!("RSA: {reason}"))
}

impl RsaKey {
    /// The RSA key in the text of a PEM file without a passphrase (`BEGIN RSA PRIVATE KEY`,
    /// `BEGIN PRIVATE KEY`); `None` when it is another kind of file, which russh reads.
    pub(crate) fn from_pem(text: &str) -> Option<Result<Self, RemoteError>> {
        let der = |kind: &str| {
            let (_, rest) = text.split_once(&format!("-----BEGIN {kind}-----"))?;
            let (body, _) = rest.split_once("-----END ")?;
            let body: String = body.split_whitespace().collect();
            // A passphrase leaves headers (`DEK-Info: ...`) in the body, which don't decode.
            base64::engine::general_purpose::STANDARD.decode(body).ok()
        };
        if let Some(der) = der("RSA PRIVATE KEY") {
            return Some(
                rsa::PrivateKey::from_pkcs1_der(&der)
                    .map_err(bad)
                    .and_then(Self::new),
            );
        }
        // Any kind of key may be in this one.
        let der = der("PRIVATE KEY")?;
        let info = match rsa::pkcs8::PrivateKeyInfoRef::try_from(der.as_slice()) {
            Ok(info) => info,
            Err(err) => return Some(Err(bad(err))),
        };
        if info.algorithm.oid != rsa::pkcs1::ALGORITHM_OID {
            return None;
        }
        Some(
            rsa::PrivateKey::from_pkcs8_der(&der)
                .map_err(bad)
                .and_then(Self::new),
        )
    }

    /// The RSA key in a key file russh has read; `None` for another kind of key.
    pub(crate) fn from_openssh(key: &PrivateKey) -> Option<Result<Self, RemoteError>> {
        let KeypairData::Rsa(pair) = key.key_data() else {
            return None;
        };
        Some(Self::from_pair(pair))
    }

    fn from_pair(pair: &RsaKeypair) -> Result<Self, RemoteError> {
        rsa::PrivateKey::try_from(pair)
            .map_err(bad)
            .and_then(Self::new)
    }

    fn new(key: rsa::PrivateKey) -> Result<Self, RemoteError> {
        if key.size() < MIN_MODULUS {
            return Err(bad("keys shorter than 2048 bits are not used"));
        }
        let public = RsaPublicKey::try_from(&key.to_public_key()).map_err(bad)?;
        Ok(Self {
            key,
            public: PublicKey::from(KeyData::Rsa(public)),
        })
    }

    pub(crate) const fn public(&self) -> &PublicKey {
        &self.public
    }

    /// The signature of `data` and its name in SSH.
    fn sign(&self, hash: HashAlg, data: &[u8]) -> Result<(&'static str, Vec<u8>), RemoteError> {
        Ok(match hash {
            HashAlg::Sha256 => (
                "rsa-sha2-256",
                SigningKey::<sha2::Sha256>::new(self.key.clone())
                    .try_sign(data)
                    .map_err(bad)?
                    .to_vec(),
            ),
            _ => (
                "rsa-sha2-512",
                SigningKey::<sha2::Sha512>::new(self.key.clone())
                    .try_sign(data)
                    .map_err(bad)?
                    .to_vec(),
            ),
        })
    }
}

/// The connection ended while signing in.
impl From<russh::SendError> for RemoteError {
    fn from(_: russh::SendError) -> Self {
        Self::Lost
    }
}

impl russh::Signer for &RsaKey {
    type Error = RemoteError;

    /// `to_sign` with the signature after it, as an agent's answer is.
    fn auth_sign(
        &mut self,
        _: &AgentIdentity,
        hash: Option<HashAlg>,
        mut to_sign: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let text = |out: &mut Vec<u8>, bytes: &[u8]| {
            out.extend(u32::try_from(bytes.len()).unwrap_or(u32::MAX).to_be_bytes());
            out.extend(bytes);
        };
        let signed = self.sign(hash.unwrap_or(HashAlg::Sha512), &to_sign);
        std::future::ready(signed.map(|(name, signature)| {
            let mut blob = Vec::new();
            text(&mut blob, name.as_bytes());
            text(&mut blob, &signature);
            text(&mut to_sign, &blob);
            to_sign
        }))
    }
}

/// The hashes to sign an RSA key with, in order. `told`: what the server said it takes
/// (`server-sig-algs`), `None` when it didn't say, or not in time: then each is tried, SHA-2
/// first, as servers since OpenSSH 8.8 refuse SHA-1 (`None`).
#[expect(
    clippy::option_option,
    reason = "russh's own answer: not told, or told that only SHA-1 is taken"
)]
pub(crate) const fn hashes(told: Option<Option<HashAlg>>) -> &'static [Option<HashAlg>] {
    match told {
        Some(Some(HashAlg::Sha256)) => &[Some(HashAlg::Sha256)],
        Some(Some(_)) => &[Some(HashAlg::Sha512)],
        Some(None) => &[None],
        None => &[Some(HashAlg::Sha512), Some(HashAlg::Sha256), None],
    }
}

pub(crate) fn is_rsa(key: &PublicKey) -> bool {
    matches!(key.algorithm(), Algorithm::Rsa { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a key file with OpenSSH's own tool; `None` where it isn't installed.
    fn make(dir: &std::path::Path, name: &str, more: &[&str]) -> Option<std::path::PathBuf> {
        let file = dir.join(name);
        let status = std::process::Command::new("ssh-keygen")
            .args(["-q", "-f"])
            .arg(&file)
            .args(if more.contains(&"ecdsa") {
                &[][..]
            } else {
                &["-t", "rsa", "-b", "2048"]
            })
            .args(more)
            .status()
            .ok()?;
        assert!(status.success(), "ssh-keygen made {name}");
        Some(file)
    }

    fn check(key: &RsaKey, file: &std::path::Path) {
        use rsa::pkcs1v15::{Signature, VerifyingKey};
        use rsa::signature::Verifier as _;
        let public = std::fs::read_to_string(file.with_extension("pub")).unwrap();
        let public = PublicKey::from_openssh(&public).unwrap();
        assert_eq!(key.public().key_data(), public.key_data(), "{file:?}");
        let verifying = key.key.to_public_key();
        for hash in [HashAlg::Sha256, HashAlg::Sha512] {
            let (_, signature) = key.sign(hash, b"data").unwrap();
            let signature = Signature::try_from(signature.as_slice()).unwrap();
            match hash {
                HashAlg::Sha256 => VerifyingKey::<sha2::Sha256>::new(verifying.clone())
                    .verify(b"data", &signature)
                    .unwrap(),
                _ => VerifyingKey::<sha2::Sha512>::new(verifying.clone())
                    .verify(b"data", &signature)
                    .unwrap(),
            }
        }
    }

    /// The formats ssh-keygen writes, with and without a passphrase.
    #[test]
    fn rsa_key_files_sign() {
        let dir = tempfile::tempdir().unwrap();
        let Some(plain) = make(dir.path(), "plain", &["-N", ""]) else {
            return;
        };
        let locked = make(dir.path(), "locked", &["-N", "open sesame"]).unwrap();
        for (file, pass) in [(&plain, None), (&locked, Some("open sesame"))] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(RsaKey::from_pem(&text).is_none(), "russh reads this one");
            let key = russh::keys::load_secret_key(file, pass).unwrap();
            check(&RsaKey::from_openssh(&key).unwrap().unwrap(), file);
        }
        for (name, format) in [("pkcs1", "PEM"), ("pkcs8", "PKCS8")] {
            let file = make(dir.path(), name, &["-N", "", "-m", format]).unwrap();
            let text = std::fs::read_to_string(&file).unwrap();
            check(&RsaKey::from_pem(&text).unwrap().unwrap(), &file);
        }
        let other = ["-N", "", "-m", "PKCS8", "-t", "ecdsa"];
        let other = make(dir.path(), "ecdsa", &other).unwrap();
        let text = std::fs::read_to_string(other).unwrap();
        assert!(RsaKey::from_pem(&text).is_none(), "not an RSA key");
    }

    #[test]
    fn sha2_comes_first_when_the_server_did_not_say() {
        assert_eq!(hashes(None)[0], Some(HashAlg::Sha512));
        assert_eq!(hashes(None).last(), Some(&None));
        assert_eq!(hashes(Some(Some(HashAlg::Sha256))), [Some(HashAlg::Sha256)]);
        assert_eq!(hashes(Some(None)), [None], "an old server");
    }
}
