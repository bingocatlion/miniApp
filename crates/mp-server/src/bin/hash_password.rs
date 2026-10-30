//! 密码哈希生成工具

use argon2::{
    password_hash::{PasswordHasher, SaltString},
    Argon2,
};
use rand::rngs::OsRng;

fn main() {
    let password = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("ADMIN_PASSWORD").ok())
        .unwrap_or_else(|| "admin123".to_string());

    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();

    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .expect("Failed to hash password")
        .to_string();

    println!("Password: {}", password);
    println!("Hash: {}", hash);
    println!();
    println!("SQL to update admin user:");
    println!(
        "UPDATE users SET password_hash = '{}' WHERE username = 'admin';",
        hash
    );
}
