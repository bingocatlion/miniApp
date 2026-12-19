//! Bounded integrity checks for stored mini-app packages.

use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt};

pub(crate) const MAX_PACKAGE_BYTES: u64 = 100 * 1024 * 1024;

/// Checks the exact length and SHA-256 of an object without buffering the package.
pub(crate) async fn matches_package_digest(
    source: impl AsyncRead + Unpin,
    size: u64,
    sha256: &[u8; 32],
) -> std::io::Result<bool> {
    if !(1..=MAX_PACKAGE_BYTES).contains(&size) {
        return Ok(false);
    }

    let mut source = source.take(size + 1);
    let mut buffer = [0; 16 * 1024];
    let mut digest = Sha256::new();
    let mut read = 0_u64;
    loop {
        let count = source.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        read += count as u64;
        digest.update(&buffer[..count]);
    }
    let actual: [u8; 32] = digest.finalize().into();
    Ok(read == size && actual == *sha256)
}

#[cfg(test)]
mod tests {
    use super::{matches_package_digest, MAX_PACKAGE_BYTES};
    use sha2::{Digest, Sha256};
    use std::io;
    use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

    /// The package check compares both content and the declared length.
    #[tokio::test]
    async fn should_reject_wrong_size_or_digest_when_package_is_read() {
        let reference = vec![7; 32 * 1024];
        let size = reference.len() as u64;
        let digest = Sha256::digest(&reference).into();
        let mut changed = reference.clone();
        changed[16 * 1024] = 9;
        assert!(matches_package_digest(reference.as_slice(), size, &digest)
            .await
            .unwrap());
        assert!(!matches_package_digest(changed.as_slice(), size, &digest)
            .await
            .unwrap());
        for declared_size in [size - 1, size + 1] {
            assert!(
                !matches_package_digest(reference.as_slice(), declared_size, &digest)
                    .await
                    .unwrap()
            );
        }
    }

    /// A read beyond the declared end fails, and an invalid declared size needs no I/O.
    #[tokio::test]
    async fn should_bound_package_reads_and_reject_invalid_sizes() {
        let source = (&b"four"[..]).chain(BrokenStream);
        assert!(!matches_package_digest(source, 3, &[0; 32]).await.unwrap());
        for size in [0, MAX_PACKAGE_BYTES + 1, u64::MAX] {
            assert!(!matches_package_digest(BrokenStream, size, &[0; 32])
                .await
                .unwrap());
        }
    }

    /// Storage stream errors propagate instead of being interpreted as valid packages.
    #[tokio::test]
    async fn should_propagate_package_read_failure() {
        let error = matches_package_digest(BrokenStream, 1, &[0; 32])
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    struct BrokenStream;

    impl AsyncRead for BrokenStream {
        /// Fails when the caller attempts any read.
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _context: &mut std::task::Context<'_>,
            _buffer: &mut ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Err(io::Error::from(io::ErrorKind::BrokenPipe)))
        }
    }
}
