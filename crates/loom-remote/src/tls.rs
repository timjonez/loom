use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Arc;
use tokio_rustls::rustls::{
    self,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};

/// Loom's self-signed certificate. Phones pin its SHA-256 fingerprint, which
/// they get from the pairing QR code, so no certificate authority is needed.
#[derive(Clone)]
pub struct TlsIdentity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    /// Lowercase hex SHA-256 of `cert_der`.
    pub fingerprint: String,
}

pub fn fingerprint(cert_der: &[u8]) -> String {
    hex::encode(Sha256::digest(cert_der))
}

impl TlsIdentity {
    pub fn generate() -> Result<Self> {
        let ck = rcgen::generate_simple_self_signed(vec!["loom.remote".to_string()])
            .context("generate Remote Control certificate")?;
        let cert_der = ck.cert.der().to_vec();
        Ok(Self {
            fingerprint: fingerprint(&cert_der),
            key_der: ck.signing_key.serialize_der(),
            cert_der,
        })
    }

    /// Reads `cert.der` and `key.der` from `dir`, creating them the first time.
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        let cert_path = dir.join("cert.der");
        let key_path = dir.join("key.der");
        if let (Ok(cert_der), Ok(key_der)) = (std::fs::read(&cert_path), std::fs::read(&key_path)) {
            return Ok(Self {
                fingerprint: fingerprint(&cert_der),
                cert_der,
                key_der,
            });
        }
        let id = Self::generate()?;
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        write_private(&key_path, &id.key_der)?;
        std::fs::write(&cert_path, &id.cert_der)
            .with_context(|| format!("write {}", cert_path.display()))?;
        Ok(id)
    }

    pub fn server_config(&self) -> Result<Arc<rustls::ServerConfig>> {
        // ring, as reqwest already uses; aws-lc-rs would add a C toolchain build.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(self.cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_der.clone())),
            )
            .context("load Remote Control certificate")?;
        Ok(Arc::new(cfg))
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("write {}", path.display()))?;
    f.write_all(bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_once_then_reuses_the_same_identity() {
        let dir = tempfile::tempdir().unwrap();
        let a = TlsIdentity::load_or_create(dir.path()).unwrap();
        let b = TlsIdentity::load_or_create(dir.path()).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        assert_eq!(a.fingerprint.len(), 64);
        a.server_config().unwrap();

        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("key.der")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
