//! Single-record Web Push content encoding as defined by RFC 8291.

use ring::{aead, agreement, hkdf, rand};
use zeroize::Zeroizing;

const RECORD_SIZE: u32 = 4096;
const HEADER_SIZE: usize = 16 + 4 + 1 + 65;
const TAG_SIZE: usize = 16;

/// Bounds a complete encrypted request body to the interoperable service limit.
pub(crate) const MAX_PLAINTEXT_SIZE: usize = RECORD_SIZE as usize - HEADER_SIZE - TAG_SIZE - 1;

struct Length<const N: usize>;

impl<const N: usize> hkdf::KeyType for Length<N> {
    fn len(&self) -> usize {
        N
    }
}

/// Expands an HKDF label into a fixed-sized input, content key or nonce.
fn expand<const N: usize>(prk: &hkdf::Prk, info: &[&[u8]]) -> Option<[u8; N]> {
    let mut result = [0; N];
    prk.expand(info, Length::<N>).ok()?.fill(&mut result).ok()?;
    Some(result)
}

/// Encodes a body from the sender's ECDH public key and derived shared secret.
fn encode_record(
    receiver_key: &[u8; 65],
    sender_key: &[u8; 65],
    auth: &[u8; 16],
    salt: &[u8; 16],
    shared: &[u8],
    plaintext: &[u8],
) -> Option<Vec<u8>> {
    if plaintext.len() > MAX_PLAINTEXT_SIZE {
        return None;
    }
    let shared_prk = hkdf::Salt::new(hkdf::HKDF_SHA256, auth).extract(shared);
    let ikm = Zeroizing::new(expand::<32>(
        &shared_prk,
        &[b"WebPush: info\0", receiver_key, sender_key],
    )?);
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(ikm.as_ref());
    let key = Zeroizing::new(expand::<16>(&prk, &[b"Content-Encoding: aes128gcm\0"])?);
    let nonce =
        aead::Nonce::assume_unique_for_key(expand::<12>(&prk, &[b"Content-Encoding: nonce\0"])?);
    let cipher =
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, key.as_ref()).ok()?);
    let mut body = Vec::with_capacity(HEADER_SIZE + plaintext.len() + TAG_SIZE + 1);
    body.extend_from_slice(salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(sender_key.len() as u8);
    body.extend_from_slice(sender_key);
    body.extend_from_slice(plaintext);
    body.push(2); // The padding delimiter of the final record.
    let tag = cipher
        .seal_in_place_separate_tag(nonce, aead::Aad::empty(), &mut body[HEADER_SIZE..])
        .ok()?;
    body.extend_from_slice(tag.as_ref());
    Some(body)
}

/// Encrypts one push message with a fresh P-256 key and salt, separate from the VAPID key.
pub(crate) fn seal(
    receiver_key: &[u8; 65],
    auth: &[u8; 16],
    plaintext: &[u8],
    random: &dyn rand::SecureRandom,
) -> Option<Vec<u8>> {
    if plaintext.len() > MAX_PLAINTEXT_SIZE {
        return None;
    }
    let sender = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, random).ok()?;
    let sender_key = sender.compute_public_key().ok()?;
    let mut salt = [0; 16];
    random.fill(&mut salt).ok()?;
    let receiver = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, receiver_key);
    agreement::agree_ephemeral(sender, &receiver, |shared| {
        encode_record(
            receiver_key,
            sender_key.as_ref().try_into().ok()?,
            auth,
            &salt,
            shared,
            plaintext,
        )
    })
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

    /// Exercises the published RFC 8291 example from ECDH output to its complete HTTP body.
    #[test]
    fn encodes_rfc8291_single_record() {
        let bytes = |value| URL_SAFE_NO_PAD.decode(value).unwrap();
        let plaintext = bytes("V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24");
        let sender = bytes(concat!(
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIg",
            "Dll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
        ));
        let receiver = bytes(concat!(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcx",
            "aOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"
        ));
        let result = encode_record(
            receiver.as_slice().try_into().unwrap(),
            sender.as_slice().try_into().unwrap(),
            bytes("BTBZMqHH6r4Tts7J_aSIgg")
                .as_slice()
                .try_into()
                .unwrap(),
            bytes("DGv6ra1nlYgDCS1FRnbzlw")
                .as_slice()
                .try_into()
                .unwrap(),
            &bytes("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"),
            &plaintext,
        );
        assert_eq!(
            result,
            Some(bytes(concat!(
                "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27ml",
                "mlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPT",
                "pK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
            )))
        );
    }
}
