//! Detached `Ed25519` manifest signing and verification for `CosmoDroid` `EROFS` releases.
//!
//! Ensures release bundles (`manifest.json` + `manifest.json.sig`) cannot be tampered with
//! even on untrusted mirrors or offline USB drives.

use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};

use crate::ImageError;

/// Hex-encoded `Ed25519` keypair generated for signing `CosmoDroid` release manifests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningKeypairHex {
    /// 32-byte secret seed encoded as 64 lowercase hex characters.
    pub private_key_hex: String,
    /// 32-byte verifying public key encoded as 64 lowercase hex characters.
    pub public_key_hex: String,
}

/// Generates a fresh cryptographically random `Ed25519` signing keypair.
pub fn generate_signing_keypair() -> SigningKeypairHex {
    let signing = SigningKey::generate(&mut OsRng);
    let verifying = signing.verifying_key();
    SigningKeypairHex {
        private_key_hex: hex::encode(signing.to_bytes()),
        public_key_hex: hex::encode(verifying.to_bytes()),
    }
}

/// Writes `cosmodroid-release.key` (`0600` on Unix) and `cosmodroid-release.pub` into `out_dir`.
///
/// Returns `(private_key_path, public_key_path)`.
pub fn write_keypair_files(
    out_dir: &Path,
    pair: &SigningKeypairHex,
) -> Result<(PathBuf, PathBuf), ImageError> {
    fs::create_dir_all(out_dir).map_err(|source| ImageError::Io {
        path: out_dir.to_path_buf(),
        source,
    })?;

    let priv_path = out_dir.join("cosmodroid-release.key");
    let pub_path = out_dir.join("cosmodroid-release.pub");

    fs::write(&priv_path, format!("{}\n", pair.private_key_hex)).map_err(|source| {
        ImageError::Io {
            path: priv_path.clone(),
            source,
        }
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&priv_path, fs::Permissions::from_mode(0o600)).map_err(|source| {
            ImageError::Io {
                path: priv_path.clone(),
                source,
            }
        })?;
    }

    fs::write(&pub_path, format!("{}\n", pair.public_key_hex)).map_err(|source| {
        ImageError::Io {
            path: pub_path.clone(),
            source,
        }
    })?;

    Ok((priv_path, pub_path))
}

/// Returns the canonical detached signature path for a manifest file (`manifest.json` -> `manifest.json.sig`).
pub fn signature_path_for(manifest_path: &Path) -> PathBuf {
    let mut os = manifest_path.as_os_str().to_os_string();
    os.push(".sig");
    PathBuf::from(os)
}

/// Produces a lowercase hex `Ed25519` signature over arbitrary manifest bytes.
pub fn sign_manifest_bytes(
    manifest_bytes: &[u8],
    private_key_hex: &str,
) -> Result<String, ImageError> {
    let key_bytes = decode_fixed_hex::<32>(private_key_hex, "private key")?;
    let signing_key = SigningKey::from_bytes(&key_bytes);
    let sig = signing_key.sign(manifest_bytes);
    Ok(hex::encode(sig.to_bytes()))
}

/// Verifies a hex-encoded `Ed25519` signature against `manifest_bytes` and `public_key_hex`.
pub fn verify_manifest_signature(
    manifest_bytes: &[u8],
    signature_hex: &str,
    public_key_hex: &str,
) -> Result<(), ImageError> {
    let pub_bytes = decode_fixed_hex::<32>(public_key_hex, "public key")?;
    let sig_bytes = decode_fixed_hex::<64>(signature_hex, "signature")?;
    let verifying_key = VerifyingKey::from_bytes(&pub_bytes).map_err(|err| {
        ImageError::SignatureInvalid(format!("invalid Ed25519 public key: {err}"))
    })?;
    let signature = Signature::from_bytes(&sig_bytes);

    verifying_key
        .verify(manifest_bytes, &signature)
        .map_err(|err| {
            ImageError::SignatureInvalid(format!("Ed25519 manifest signature mismatch: {err}"))
        })
}

/// Signs `manifest_path` using the hex private key stored in `private_key_path`,
/// writing `<manifest_path>.sig` atomically and returning the signature file path.
pub fn sign_manifest_file(
    manifest_path: &Path,
    private_key_path: &Path,
) -> Result<PathBuf, ImageError> {
    let manifest_bytes = fs::read(manifest_path).map_err(|source| ImageError::Io {
        path: manifest_path.to_path_buf(),
        source,
    })?;
    let private_hex = fs::read_to_string(private_key_path).map_err(|source| ImageError::Io {
        path: private_key_path.to_path_buf(),
        source,
    })?;
    let sig_hex = sign_manifest_bytes(&manifest_bytes, &private_hex)?;
    let sig_path = signature_path_for(manifest_path);
    let tmp_path = sig_path.with_extension("sig.tmp");
    fs::write(&tmp_path, format!("{sig_hex}\n")).map_err(|source| ImageError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    fs::rename(&tmp_path, &sig_path).map_err(|source| ImageError::Io {
        path: sig_path.clone(),
        source,
    })?;
    Ok(sig_path)
}

/// Verifies `manifest_path` against its sibling `<manifest_path>.sig` using either a raw hex
/// public key or a path to a `.pub` key file.
pub fn verify_manifest_file(
    manifest_path: &Path,
    public_key_or_path: &str,
) -> Result<(), ImageError> {
    let sig_path = signature_path_for(manifest_path);
    if !sig_path.is_file() {
        return Err(ImageError::SignatureInvalid(format!(
            "detached signature file not found: {}",
            sig_path.display()
        )));
    }

    let manifest_bytes = fs::read(manifest_path).map_err(|source| ImageError::Io {
        path: manifest_path.to_path_buf(),
        source,
    })?;
    let sig_hex = fs::read_to_string(&sig_path).map_err(|source| ImageError::Io {
        path: sig_path,
        source,
    })?;

    let pub_hex = resolve_public_key_hex(public_key_or_path)?;
    verify_manifest_signature(&manifest_bytes, &sig_hex, &pub_hex)
}

fn resolve_public_key_hex(input: &str) -> Result<String, ImageError> {
    let trimmed = input.trim();
    let candidate = Path::new(trimmed);
    if candidate.is_file() {
        fs::read_to_string(candidate).map_err(|source| ImageError::Io {
            path: candidate.to_path_buf(),
            source,
        })
    } else {
        Ok(trimmed.to_string())
    }
}

fn decode_fixed_hex<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], ImageError> {
    let decoded = hex::decode(raw.trim()).map_err(|err| {
        ImageError::SignatureInvalid(format!("invalid hex in Ed25519 {label}: {err}"))
    })?;
    decoded.try_into().map_err(|bytes: Vec<u8>| {
        ImageError::SignatureInvalid(format!(
            "Ed25519 {label} must be {N} bytes, got {}",
            bytes.len()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn signs_and_verifies_valid_manifest_and_rejects_tampering() {
        let pair = generate_signing_keypair();
        let other_pair = generate_signing_keypair();
        let payload = br#"{"id":"aosp-15-x86_64","android_api_level":35}"#;

        let sig = sign_manifest_bytes(payload, &pair.private_key_hex).unwrap();
        verify_manifest_signature(payload, &sig, &pair.public_key_hex).unwrap();

        // Tampered payload must fail
        let tampered = br#"{"id":"aosp-15-x86_64","android_api_level":36}"#;
        let err = verify_manifest_signature(tampered, &sig, &pair.public_key_hex).unwrap_err();
        assert!(matches!(err, ImageError::SignatureInvalid(_)));

        // Wrong public key must fail
        let wrong_key = verify_manifest_signature(payload, &sig, &other_pair.public_key_hex);
        assert!(matches!(wrong_key, Err(ImageError::SignatureInvalid(_))));
    }

    #[test]
    fn writes_keypair_files_and_verifies_detached_manifest_file() {
        let root = std::env::temp_dir().join(format!("cd-sig-{}", Uuid::new_v4()));
        let pair = generate_signing_keypair();
        let (priv_path, pub_path) = write_keypair_files(&root, &pair).unwrap();

        let manifest_path = root.join("manifest.json");
        fs::write(&manifest_path, b"{\"schema\":1}").unwrap();

        let sig_path = sign_manifest_file(&manifest_path, &priv_path).unwrap();
        assert!(sig_path.is_file());

        verify_manifest_file(&manifest_path, &pub_path.to_string_lossy()).unwrap();
        verify_manifest_file(&manifest_path, &pair.public_key_hex).unwrap();

        let _ = fs::remove_dir_all(&root);
    }
}
