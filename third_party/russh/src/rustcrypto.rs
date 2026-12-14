// Arke: the part of ring's API the ciphers use (`aead` and `error`), on RustCrypto crates, so
// the SSH transport needs no C library. Same types, same semantics as ring 0.17:
// - AES-GCM: `BoundKey` keys with a `NonceSequence`, `open_in_place` taking the tag at the end
//   of the buffer, `seal_in_place_separate_tag`.
// - chacha20-poly1305@openssh.com: the first 32 key bytes are K_2 (payload and Poly1305 key),
//   the last 32 are K_1 (packet length); the nonce is the sequence number, big-endian, at the
//   end of IETF ChaCha20's 96-bit nonce, which for SSH's packet sizes matches OpenSSH's 64-bit
//   nonce and counter. The tag is checked, in constant time, before anything is decrypted.

pub(crate) mod error {
    /// An AEAD operation failed: a wrong tag, a wrong key length or a nonce sequence ended.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Unspecified;
}

pub(crate) mod aead {
    use aes_gcm::aead::{AeadInOut, KeyInit};
    use aes_gcm::{Aes128Gcm, Aes256Gcm};

    use super::error::Unspecified;

    pub const NONCE_LEN: usize = 12;
    const TAG_LEN: usize = 16;

    /// An AEAD algorithm: its key length.
    pub struct Algorithm {
        key_len: usize,
    }

    impl Algorithm {
        pub fn key_len(&self) -> usize {
            self.key_len
        }

        pub fn nonce_len(&self) -> usize {
            NONCE_LEN
        }

        pub fn tag_len(&self) -> usize {
            TAG_LEN
        }
    }

    pub static AES_128_GCM: Algorithm = Algorithm { key_len: 16 };
    pub static AES_256_GCM: Algorithm = Algorithm { key_len: 32 };

    enum Gcm {
        Aes128(Box<Aes128Gcm>),
        Aes256(Box<Aes256Gcm>),
    }

    /// A key not yet bound to a nonce sequence.
    pub struct UnboundKey {
        algorithm: &'static Algorithm,
        gcm: Gcm,
    }

    impl UnboundKey {
        pub fn new(algorithm: &'static Algorithm, key: &[u8]) -> Result<Self, Unspecified> {
            if key.len() != algorithm.key_len {
                return Err(Unspecified);
            }
            let gcm = match key.len() {
                16 => Gcm::Aes128(Box::new(
                    Aes128Gcm::new_from_slice(key).map_err(|_| Unspecified)?,
                )),
                _ => Gcm::Aes256(Box::new(
                    Aes256Gcm::new_from_slice(key).map_err(|_| Unspecified)?,
                )),
            };
            Ok(Self { algorithm, gcm })
        }
    }

    /// A nonce used once with a key.
    pub struct Nonce([u8; NONCE_LEN]);

    impl Nonce {
        pub fn assume_unique_for_key(nonce: [u8; NONCE_LEN]) -> Self {
            Self(nonce)
        }
    }

    /// The nonces a bound key uses, one per message.
    pub trait NonceSequence {
        fn advance(&mut self) -> Result<Nonce, Unspecified>;
    }

    /// Associated data authenticated along with the message.
    pub struct Aad<A>(A);

    impl<A: AsRef<[u8]>> Aad<A> {
        pub fn from(aad: A) -> Self {
            Self(aad)
        }
    }

    /// A key bound to its nonce sequence.
    pub trait BoundKey<N: NonceSequence> {
        fn new(key: UnboundKey, nonce_sequence: N) -> Self;
        fn algorithm(&self) -> &'static Algorithm;
    }

    pub struct OpeningKey<N: NonceSequence> {
        key: UnboundKey,
        nonces: N,
    }

    pub struct SealingKey<N: NonceSequence> {
        key: UnboundKey,
        nonces: N,
    }

    impl<N: NonceSequence> BoundKey<N> for OpeningKey<N> {
        fn new(key: UnboundKey, nonces: N) -> Self {
            Self { key, nonces }
        }

        fn algorithm(&self) -> &'static Algorithm {
            self.key.algorithm
        }
    }

    impl<N: NonceSequence> BoundKey<N> for SealingKey<N> {
        fn new(key: UnboundKey, nonces: N) -> Self {
            Self { key, nonces }
        }

        fn algorithm(&self) -> &'static Algorithm {
            self.key.algorithm
        }
    }

    /// A tag returned by [`SealingKey::seal_in_place_separate_tag`].
    pub struct Tag([u8; TAG_LEN]);

    impl AsRef<[u8]> for Tag {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }

    impl<N: NonceSequence> OpeningKey<N> {
        /// Authenticates and decrypts `in_out`, the ciphertext followed by its tag; on success
        /// returns the plaintext, which is `in_out` without the tag.
        pub fn open_in_place<'a, A: AsRef<[u8]>>(
            &mut self,
            aad: Aad<A>,
            in_out: &'a mut [u8],
        ) -> Result<&'a mut [u8], Unspecified> {
            let nonce = self.nonces.advance()?;
            let length = in_out.len().checked_sub(TAG_LEN).ok_or(Unspecified)?;
            let (data, tag) = in_out.split_at_mut(length);
            let nonce = aes_gcm::Nonce::from(nonce.0);
            let tag = aes_gcm::Tag::try_from(&*tag).map_err(|_| Unspecified)?;
            match &self.key.gcm {
                Gcm::Aes128(gcm) => {
                    gcm.decrypt_inout_detached(&nonce, aad.0.as_ref(), (&mut *data).into(), &tag)
                }
                Gcm::Aes256(gcm) => {
                    gcm.decrypt_inout_detached(&nonce, aad.0.as_ref(), (&mut *data).into(), &tag)
                }
            }
            .map_err(|_| Unspecified)?;
            Ok(data)
        }
    }

    impl<N: NonceSequence> SealingKey<N> {
        /// Encrypts `in_out` in place and returns its tag.
        pub fn seal_in_place_separate_tag<A: AsRef<[u8]>>(
            &mut self,
            aad: Aad<A>,
            in_out: &mut [u8],
        ) -> Result<Tag, Unspecified> {
            let nonce = self.nonces.advance()?;
            let nonce = aes_gcm::Nonce::from(nonce.0);
            let tag = match &self.key.gcm {
                Gcm::Aes128(gcm) => gcm.encrypt_inout_detached(&nonce, aad.0.as_ref(), (&mut *in_out).into()),
                Gcm::Aes256(gcm) => gcm.encrypt_inout_detached(&nonce, aad.0.as_ref(), (&mut *in_out).into()),
            }
            .map_err(|_| Unspecified)?;
            let mut out = [0; TAG_LEN];
            out.copy_from_slice(&tag);
            Ok(Tag(out))
        }
    }

    /// chacha20-poly1305@openssh.com, as ring's module of the same name.
    pub mod chacha20_poly1305_openssh {
        use chacha20::ChaCha20;
        use chacha20::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
        use poly1305::Poly1305;
        use poly1305::universal_hash::KeyInit;
        use subtle::ConstantTimeEq;

        use super::super::error::Unspecified;

        pub const KEY_LEN: usize = 64;
        pub const TAG_LEN: usize = 16;
        const PACKET_LENGTH_LEN: usize = 4;

        struct Key {
            /// The packet length's key: the key material's second half.
            k_1: [u8; 32],
            /// The payload's and Poly1305's key: the first half.
            k_2: [u8; 32],
        }

        impl Key {
            fn new(material: &[u8; KEY_LEN]) -> Self {
                let mut k_1 = [0; 32];
                let mut k_2 = [0; 32];
                k_2.copy_from_slice(&material[..32]);
                k_1.copy_from_slice(&material[32..]);
                Self { k_1, k_2 }
            }

            fn cipher(key: &[u8; 32], sequence_number: u32) -> ChaCha20 {
                let [s0, s1, s2, s3] = sequence_number.to_be_bytes();
                let nonce = [0, 0, 0, 0, 0, 0, 0, 0, s0, s1, s2, s3];
                ChaCha20::new(&(*key).into(), &nonce.into())
            }

            /// The Poly1305 key (the first 32 bytes of K_2's block 0), and K_2's stream from
            /// block 1 for the payload.
            fn payload(&self, sequence_number: u32) -> (Poly1305, ChaCha20) {
                let mut stream = Self::cipher(&self.k_2, sequence_number);
                let mut poly_key = [0u8; 32];
                stream.apply_keystream(&mut poly_key);
                stream.seek(64u64);
                (Poly1305::new(&poly_key.into()), stream)
            }

            fn length(&self, sequence_number: u32, length: &mut [u8]) {
                Self::cipher(&self.k_1, sequence_number).apply_keystream(length);
            }
        }

        pub struct SealingKey {
            key: Key,
        }

        impl SealingKey {
            pub fn new(key_material: &[u8; KEY_LEN]) -> Self {
                Self {
                    key: Key::new(key_material),
                }
            }

            /// Encrypts `packet_length||plaintext` in place and writes the tag.
            ///
            /// # Panics
            ///
            /// If `plaintext_in_ciphertext_out` is shorter than a packet length.
            pub fn seal_in_place(
                &self,
                sequence_number: u32,
                plaintext_in_ciphertext_out: &mut [u8],
                tag_out: &mut [u8; TAG_LEN],
            ) {
                let (length, payload) =
                    plaintext_in_ciphertext_out.split_at_mut(PACKET_LENGTH_LEN);
                self.key.length(sequence_number, length);
                let (poly, mut stream) = self.key.payload(sequence_number);
                stream.apply_keystream(payload);
                let tag = poly.compute_unpadded(plaintext_in_ciphertext_out);
                tag_out.copy_from_slice(&tag);
            }
        }

        pub struct OpeningKey {
            key: Key,
        }

        impl OpeningKey {
            pub fn new(key_material: &[u8; KEY_LEN]) -> Self {
                Self {
                    key: Key::new(key_material),
                }
            }

            /// The decrypted packet length, not yet authenticated.
            pub fn decrypt_packet_length(
                &self,
                sequence_number: u32,
                encrypted_packet_length: [u8; PACKET_LENGTH_LEN],
            ) -> [u8; PACKET_LENGTH_LEN] {
                let mut length = encrypted_packet_length;
                self.key.length(sequence_number, &mut length);
                length
            }

            /// Checks the tag of `encrypted_packet_length||ciphertext`, then decrypts the
            /// ciphertext in place and returns it.
            pub fn open_in_place<'a>(
                &self,
                sequence_number: u32,
                ciphertext_in_plaintext_out: &'a mut [u8],
                tag: &[u8; TAG_LEN],
            ) -> Result<&'a [u8], Unspecified> {
                if ciphertext_in_plaintext_out.len() < PACKET_LENGTH_LEN {
                    return Err(Unspecified);
                }
                let (poly, mut stream) = self.key.payload(sequence_number);
                let expected = poly.compute_unpadded(ciphertext_in_plaintext_out);
                if !bool::from(expected.as_slice().ct_eq(tag)) {
                    return Err(Unspecified);
                }
                let payload = &mut ciphertext_in_plaintext_out[PACKET_LENGTH_LEN..];
                stream.apply_keystream(payload);
                Ok(payload)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::aead::chacha20_poly1305_openssh::{OpeningKey, SealingKey, TAG_LEN};

    #[test]
    fn openssh_chacha_round_trips_and_rejects_a_flipped_bit() {
        let key: [u8; 64] = std::array::from_fn(|i| i as u8);
        let mut packet = *b"\0\0\0\x0cpadding+data";
        let mut tag = [0u8; TAG_LEN];
        SealingKey::new(&key).seal_in_place(7, &mut packet, &mut tag);
        assert_ne!(&packet[4..], b"padding+data");
        let opening = OpeningKey::new(&key);
        let length = opening.decrypt_packet_length(7, packet[..4].try_into().unwrap());
        assert_eq!(length, [0, 0, 0, 12]);
        let mut flipped = packet;
        flipped[6] ^= 1;
        assert!(opening.open_in_place(7, &mut flipped, &tag).is_err());
        assert_eq!(opening.open_in_place(7, &mut packet, &tag).unwrap(), b"padding+data");
    }
}
