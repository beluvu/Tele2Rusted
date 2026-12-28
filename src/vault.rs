use anyhow::{Result, anyhow, ensure};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, OsRng, Payload, rand_core::RngCore},
};
use zeroize::Zeroizing;

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    OsRng.fill_bytes(&mut out);
    out
}
pub struct Vault {
    salt: [u8; 16],
    cipher: XChaCha20Poly1305,
}
impl Vault {
    pub fn new(password: &str, salt: [u8; 16]) -> Result<Self> {
        let mut key = Zeroizing::new([0u8; 32]);
        argon2::Argon2::default()
            .hash_password_into(password.as_bytes(), &salt, &mut *key)
            .map_err(|_| anyhow!("Key derivation failed"))?;
        Ok(Self {
            salt,
            cipher: XChaCha20Poly1305::new((&*key).into()),
        })
    }
    pub fn from_header(password: &str, data: &[u8]) -> Result<Self> {
        Self::new(
            password,
            data.get(..16)
                .ok_or(anyhow!("Truncated header"))?
                .try_into()?,
        )
    }
    pub fn seal(&self, aad: &[u8], msg: &[u8]) -> Result<Vec<u8>> {
        let nonce = random::<24>();
        let encrypted = self
            .cipher
            .encrypt((&nonce).into(), Payload { msg, aad })
            .map_err(|_| anyhow!("Encryption failed"))?;
        Ok([self.salt.as_slice(), &nonce, &encrypted].concat())
    }
    pub fn open(&self, aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            data.len() >= 56 && data[..16] == self.salt,
            "Invalid header"
        );
        self.cipher
            .decrypt(
                (&data[16..40]).into(),
                Payload {
                    msg: &data[40..],
                    aad,
                },
            )
            .map_err(|_| anyhow!("Wrong password or damaged data"))
    }
}
#[test]
fn authentication() {
    let v = Vault::new("test", [0; 16]).unwrap();
    let mut b = v.seal(b"index", b"hello").unwrap();
    assert_eq!(v.open(b"index", &b).unwrap(), b"hello");
    assert!(v.open(b"part", &b).is_err());
    assert!(v.open(b"index", &b[..20]).is_err());
    assert!(
        Vault::from_header("other", &b)
            .unwrap()
            .open(b"index", &b)
            .is_err()
    );
    b[45] ^= 1;
    assert!(v.open(b"index", &b).is_err());
}
