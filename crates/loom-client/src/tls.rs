//! TLS client configuration with SHA-256 leaf-certificate pinning.

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tokio_rustls::rustls;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
#[allow(deprecated)]
use tokio_rustls::rustls::crypto::ring::default_provider;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{DigitallySignedStruct, SignatureScheme};

#[derive(Debug)]
struct PinnedCertVerifier {
    expected_fp: Option<String>,
    observed_fp: Arc<Mutex<Option<String>>>,
    supported: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let digest = Sha256::digest(end_entity.as_ref());
        let actual = hex::encode(digest);
        *self.observed_fp.lock().expect("observed_fp lock") = Some(actual.clone());
        if let Some(expected) = &self.expected_fp
            && actual != expected.to_ascii_lowercase()
        {
            return Err(rustls::Error::General(format!(
                "TLS certificate fingerprint mismatch: expected {expected}, got {actual}"
            )));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.supported)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.supported)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported.supported_schemes()
    }
}

/// Builds a `rustls::ClientConfig` that pins the server's leaf certificate
/// SHA-256 fingerprint (when `expected_fp` is `Some`), or records the observed
/// fingerprint for interactive verification (when `None`).
pub fn pinned_client_config(
    expected_fp: Option<String>,
) -> Result<(Arc<rustls::ClientConfig>, Arc<Mutex<Option<String>>>)> {
    if let Some(fp) = &expected_fp {
        if fp.len() != 64 || !fp.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("invalid SHA-256 certificate fingerprint: {fp}");
        }
    }
    #[allow(deprecated)]
    let provider = Arc::new(default_provider());
    let observed = Arc::new(Mutex::new(None));
    let verifier = Arc::new(PinnedCertVerifier {
        expected_fp: expected_fp.map(|s| s.to_ascii_lowercase()),
        observed_fp: observed.clone(),
        supported: provider.signature_verification_algorithms,
    });
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok((Arc::new(cfg), observed))
}
