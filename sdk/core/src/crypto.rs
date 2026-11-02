//! 文件加密解密模块
//!
//! 支持 AES-CBC, AES-GCM, ChaCha20 加密算法
//!
//! 注意：此模块在WASM环境下功能受限，部分加密操作需要在原生环境执行

use crate::errors::{Result, SdkError};
use crate::file_models::EncryptType;

use sha2::{Digest, Sha256};

/// 加密密钥长度 (AES-256)
pub const KEY_SIZE: usize = 32;

/// IV/Nonce 长度
pub const IV_SIZE: usize = 16;

/// AES-GCM Nonce 长度
pub const GCM_NONCE_SIZE: usize = 12;

/// ChaCha20 Nonce 长度
pub const CHACHA_NONCE_SIZE: usize = 12;

/// 加密结果
#[derive(Debug, Clone)]
pub struct EncryptedData {
    /// 加密后的数据
    pub ciphertext: Vec<u8>,
    /// IV/Nonce
    pub iv: Vec<u8>,
    /// 认证标签 (仅用于 AEAD 模式)
    pub tag: Option<Vec<u8>>,
}

/// 解密结果
#[derive(Debug, Clone)]
pub struct DecryptedData {
    /// 解密后的明文
    pub plaintext: Vec<u8>,
}

/// 文件加密器
pub struct FileEncryptor {
    encrypt_type: EncryptType,
    #[allow(dead_code)]
    key: Vec<u8>,
}

impl FileEncryptor {
    /// 创建新的加密器
    pub fn new(encrypt_type: EncryptType, key: &[u8]) -> Result<Self> {
        if key.len() != KEY_SIZE {
            return Err(SdkError::Validation(format!(
                "密钥长度必须为 {} 字节，当前为 {} 字节",
                KEY_SIZE,
                key.len()
            )));
        }

        Ok(Self {
            encrypt_type,
            key: key.to_vec(),
        })
    }

    /// 从密码派生密钥
    pub fn from_password(encrypt_type: EncryptType, password: &str, salt: &[u8]) -> Result<Self> {
        let key = derive_key(password, salt)?;
        Self::new(encrypt_type, &key)
    }

    /// 获取加密类型
    pub fn encrypt_type(&self) -> EncryptType {
        self.encrypt_type
    }

    /// 加密数据
    pub fn encrypt(&self, plaintext: &[u8]) -> Result<EncryptedData> {
        match self.encrypt_type {
            EncryptType::None => Ok(EncryptedData {
                ciphertext: plaintext.to_vec(),
                iv: Vec::new(),
                tag: None,
            }),
            EncryptType::AesCbc => self.encrypt_aes_cbc(plaintext),
            EncryptType::AesGcm => self.encrypt_aes_gcm(plaintext),
            EncryptType::ChaCha20 => self.encrypt_chacha20(plaintext),
        }
    }

    /// 解密数据
    pub fn decrypt(&self, encrypted: &EncryptedData) -> Result<DecryptedData> {
        match self.encrypt_type {
            EncryptType::None => Ok(DecryptedData {
                plaintext: encrypted.ciphertext.clone(),
            }),
            EncryptType::AesCbc => self.decrypt_aes_cbc(encrypted),
            EncryptType::AesGcm => self.decrypt_aes_gcm(encrypted),
            EncryptType::ChaCha20 => self.decrypt_chacha20(encrypted),
        }
    }

    /// AES-CBC 加密
    fn encrypt_aes_cbc(&self, plaintext: &[u8]) -> Result<EncryptedData> {
        use cbc::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;

        // 生成随机 IV
        let iv = generate_random_bytes(IV_SIZE);

        // 创建加密器
        let cipher = Aes256CbcEnc::new_from_slices(&self.key, &iv)
            .map_err(|e| SdkError::Crypto(format!("初始化AES-CBC失败: {}", e)))?;

        // 计算填充后的大小
        let padded_len = ((plaintext.len() / 16) + 1) * 16;
        let mut buffer = vec![0u8; padded_len];
        buffer[..plaintext.len()].copy_from_slice(plaintext);

        let ciphertext = cipher
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, plaintext.len())
            .map_err(|e| SdkError::Crypto(format!("AES-CBC加密失败: {:?}", e)))?
            .to_vec();

        Ok(EncryptedData {
            ciphertext,
            iv,
            tag: None,
        })
    }

    /// AES-CBC 解密
    fn decrypt_aes_cbc(&self, encrypted: &EncryptedData) -> Result<DecryptedData> {
        use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
        type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;

        let cipher = Aes256CbcDec::new_from_slices(&self.key, &encrypted.iv)
            .map_err(|e| SdkError::Crypto(format!("初始化AES-CBC解密失败: {}", e)))?;

        let mut buffer = encrypted.ciphertext.clone();
        let plaintext = cipher
            .decrypt_padded_mut::<Pkcs7>(&mut buffer)
            .map_err(|e| SdkError::Crypto(format!("AES-CBC解密失败: {:?}", e)))?
            .to_vec();

        Ok(DecryptedData { plaintext })
    }

    /// AES-GCM 加密
    fn encrypt_aes_gcm(&self, plaintext: &[u8]) -> Result<EncryptedData> {
        use aes_gcm::{
            aead::{Aead, KeyInit},
            Aes256Gcm, Nonce,
        };

        let nonce_bytes = generate_random_bytes(GCM_NONCE_SIZE);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| SdkError::Crypto(format!("初始化AES-GCM失败: {}", e)))?;

        let ciphertext = cipher
            .encrypt(nonce, plaintext)
            .map_err(|e| SdkError::Crypto(format!("AES-GCM加密失败: {}", e)))?;

        // AES-GCM 的认证标签已包含在 ciphertext 末尾 (16 bytes)
        Ok(EncryptedData {
            ciphertext,
            iv: nonce_bytes,
            tag: None, // Tag is appended to ciphertext
        })
    }

    /// AES-GCM 解密
    fn decrypt_aes_gcm(&self, encrypted: &EncryptedData) -> Result<DecryptedData> {
        use aes_gcm::{
            aead::{Aead, KeyInit},
            Aes256Gcm, Nonce,
        };

        let nonce = Nonce::from_slice(&encrypted.iv);

        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| SdkError::Crypto(format!("初始化AES-GCM解密失败: {}", e)))?;

        let plaintext = cipher
            .decrypt(nonce, encrypted.ciphertext.as_ref())
            .map_err(|e| SdkError::Crypto(format!("AES-GCM解密失败: {}", e)))?;

        Ok(DecryptedData { plaintext })
    }

    /// ChaCha20-Poly1305 加密
    fn encrypt_chacha20(&self, plaintext: &[u8]) -> Result<EncryptedData> {
        use chacha20poly1305::{
            aead::{Aead, KeyInit},
            ChaCha20Poly1305, Nonce,
        };

        let nonce_bytes = generate_random_bytes(CHACHA_NONCE_SIZE);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let cipher = ChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|e| SdkError::Crypto(format!("初始化ChaCha20失败: {}", e)))?;

        let ciphertext = cipher
            .encrypt(nonce, plaintext)
            .map_err(|e| SdkError::Crypto(format!("ChaCha20加密失败: {}", e)))?;

        Ok(EncryptedData {
            ciphertext,
            iv: nonce_bytes,
            tag: None,
        })
    }

    /// ChaCha20-Poly1305 解密
    fn decrypt_chacha20(&self, encrypted: &EncryptedData) -> Result<DecryptedData> {
        use chacha20poly1305::{
            aead::{Aead, KeyInit},
            ChaCha20Poly1305, Nonce,
        };

        let nonce = Nonce::from_slice(&encrypted.iv);

        let cipher = ChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|e| SdkError::Crypto(format!("初始化ChaCha20解密失败: {}", e)))?;

        let plaintext = cipher
            .decrypt(nonce, encrypted.ciphertext.as_ref())
            .map_err(|e| SdkError::Crypto(format!("ChaCha20解密失败: {}", e)))?;

        Ok(DecryptedData { plaintext })
    }
}

/// 从密码派生密钥 (使用 PBKDF2-SHA256)
pub fn derive_key(password: &str, salt: &[u8]) -> Result<Vec<u8>> {
    use pbkdf2::pbkdf2_hmac;

    let mut key = vec![0u8; KEY_SIZE];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, 100_000, &mut key);
    Ok(key)
}

/// 生成随机字节
pub fn generate_random_bytes(len: usize) -> Vec<u8> {
    use rand::RngCore;
    let mut rng = rand::thread_rng();
    let mut bytes = vec![0u8; len];
    rng.fill_bytes(&mut bytes);
    bytes
}

/// 生成随机盐值
pub fn generate_salt() -> Vec<u8> {
    generate_random_bytes(32)
}

/// 计算数据的 MD5 哈希
pub fn calculate_md5(data: &[u8]) -> String {
    format!("{:x}", md5::compute(data))
}

/// 计算数据的 SHA256 哈希
pub fn calculate_sha256(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let result = hasher.finalize();
    hex::encode(result)
}

/// 将加密数据序列化为字节数组
pub fn serialize_encrypted(encrypted: &EncryptedData) -> Vec<u8> {
    let mut result = Vec::new();

    // 写入 IV 长度 (4 bytes)
    result.extend_from_slice(&(encrypted.iv.len() as u32).to_le_bytes());
    // 写入 IV
    result.extend_from_slice(&encrypted.iv);
    // 写入密文长度 (8 bytes)
    result.extend_from_slice(&(encrypted.ciphertext.len() as u64).to_le_bytes());
    // 写入密文
    result.extend_from_slice(&encrypted.ciphertext);

    result
}

/// 从字节数组反序列化加密数据
pub fn deserialize_encrypted(data: &[u8]) -> Result<EncryptedData> {
    let (encrypted, _) = deserialize_encrypted_with_len(data)?;
    Ok(encrypted)
}

/// 从字节数组反序列化加密数据，并返回消耗的字节数
pub fn deserialize_encrypted_with_len(data: &[u8]) -> Result<(EncryptedData, usize)> {
    if data.len() < 4 {
        return Err(SdkError::Crypto("数据太短".to_string()));
    }

    // 读取 IV 长度
    let iv_len = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
    let mut offset = 4;

    if data.len() < offset + iv_len {
        return Err(SdkError::Crypto("数据格式错误: IV不完整".to_string()));
    }

    let iv = data[offset..offset + iv_len].to_vec();
    offset += iv_len;

    // 读取密文长度 (8 bytes)
    if data.len() < offset + 8 {
        // 兼容旧格式：如果没有长度字段，假设剩余全部是密文
        // 注意：这只有在旧格式数据确实没有长度字段时才有效
        // 但旧格式 IV 后直接是密文。如果密文前8字节看起来像长度... 这是一个风险。
        // 鉴于这是开发环境，我们强制要求新格式。
        return Err(SdkError::Crypto("数据格式错误: 缺少密文长度".to_string()));
    }

    let ciphertext_len = u64::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
        data[offset + 4],
        data[offset + 5],
        data[offset + 6],
        data[offset + 7],
    ]) as usize;
    offset += 8;

    if data.len() < offset + ciphertext_len {
        return Err(SdkError::Crypto("数据格式错误: 密文不完整".to_string()));
    }

    let ciphertext = data[offset..offset + ciphertext_len].to_vec();
    offset += ciphertext_len;

    Ok((
        EncryptedData {
            ciphertext,
            iv,
            tag: None,
        },
        offset,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_md5() {
        let data = b"hello world";
        let hash = calculate_md5(data);
        assert_eq!(hash, "5eb63bbbe01eeed093cb22bb8f5acdc3");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_encrypt_decrypt_none() {
        let encryptor = FileEncryptor::new(EncryptType::None, &[0u8; 32]).unwrap();
        let plaintext = b"Hello, World!";

        let encrypted = encryptor.encrypt(plaintext).unwrap();
        assert_eq!(encrypted.ciphertext, plaintext);

        let decrypted = encryptor.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted.plaintext, plaintext);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_encrypt_decrypt_aes_cbc() {
        let key = generate_random_bytes(32);
        let encryptor = FileEncryptor::new(EncryptType::AesCbc, &key).unwrap();
        let plaintext = b"Hello, World! This is a test message.";

        let encrypted = encryptor.encrypt(plaintext).unwrap();
        assert_ne!(encrypted.ciphertext, plaintext.as_slice());
        assert_eq!(encrypted.iv.len(), IV_SIZE);

        let decrypted = encryptor.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted.plaintext, plaintext);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_encrypt_decrypt_aes_gcm() {
        let key = generate_random_bytes(32);
        let encryptor = FileEncryptor::new(EncryptType::AesGcm, &key).unwrap();
        let plaintext = b"Hello, World! This is a test message.";

        let encrypted = encryptor.encrypt(plaintext).unwrap();
        assert_ne!(encrypted.ciphertext, plaintext.as_slice());
        assert_eq!(encrypted.iv.len(), GCM_NONCE_SIZE);

        let decrypted = encryptor.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted.plaintext, plaintext);
    }

    #[test]
    fn test_encrypt_decrypt_chacha20() {
        let key = generate_random_bytes(32);
        let encryptor = FileEncryptor::new(EncryptType::ChaCha20, &key).unwrap();
        let plaintext = b"Hello, World! This is a test message.";

        let encrypted = encryptor.encrypt(plaintext).unwrap();
        assert_ne!(encrypted.ciphertext, plaintext.as_slice());
        assert_eq!(encrypted.iv.len(), CHACHA_NONCE_SIZE);

        let decrypted = encryptor.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted.plaintext, plaintext);
    }

    #[test]
    fn test_derive_key() {
        let password = "my_secure_password";
        let salt = generate_salt();

        let key = derive_key(password, &salt).unwrap();
        assert_eq!(key.len(), KEY_SIZE);

        // 相同密码和盐应产生相同密钥
        let key2 = derive_key(password, &salt).unwrap();
        assert_eq!(key, key2);
    }

    #[test]
    fn test_serialize_deserialize() {
        let encrypted = EncryptedData {
            ciphertext: vec![1, 2, 3, 4, 5],
            iv: vec![10, 20, 30, 40],
            tag: None,
        };

        let serialized = serialize_encrypted(&encrypted);
        let deserialized = deserialize_encrypted(&serialized).unwrap();

        assert_eq!(deserialized.iv, encrypted.iv);
        assert_eq!(deserialized.ciphertext, encrypted.ciphertext);
    }
}
