//! TLS configuration per base URL: system trust, strict certificate pinning, and
//! mTLS client certificates (PKCS#12). Ported from `util/CertUtil.kt`.

use crate::db::ClientCertificate;
use crate::repository::Repository;
use anyhow::{Context, Result, anyhow};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use std::sync::{Arc, LazyLock};

static PROVIDER: LazyLock<Arc<rustls::crypto::CryptoProvider>> = LazyLock::new(|| {
    #[allow(deprecated)] // ring has no post-quantum key exchange; acceptable for ntfy servers
    Arc::new(rustls::crypto::ring::default_provider())
});

static SYSTEM_ROOTS: LazyLock<Arc<RootCertStore>> = LazyLock::new(|| {
    let mut roots = RootCertStore::empty();
    let result = rustls_native_certs::load_native_certs();
    for e in &result.errors {
        log::warn!("Error loading system certificate: {e}");
    }
    let (added, ignored) = roots.add_parsable_certificates(result.certs);
    log::debug!("Loaded {added} system root certificates ({ignored} ignored)");
    Arc::new(roots)
});

pub fn install_default_provider() {
    let _ = rustls::crypto::CryptoProvider::install_default((**PROVIDER).clone());
}

/// Builds the rustls config for `base_url`: pinned cert (strict) or system trust, plus optional client cert.
pub fn tls_config(repository: &Repository, base_url: &str) -> ClientConfig {
    let pinned = repository.get_trusted_certificate(base_url);
    let client = repository.get_client_certificate(base_url);
    build_config(
        pinned.as_ref().map(|p| p.pem.as_str()),
        client.as_ref(),
        base_url,
    )
}

fn build_config(
    pinned_pem: Option<&str>,
    client: Option<&ClientCertificate>,
    base_url: &str,
) -> ClientConfig {
    let builder = ClientConfig::builder_with_provider(PROVIDER.clone())
        .with_safe_default_protocol_versions()
        .unwrap();
    let pinned = pinned_pem.and_then(|pem| match parse_pem_certificate(pem) {
        Ok(der) => Some(der),
        Err(e) => {
            log::warn!("Failed to parse pinned certificate for {base_url}, falling back to system trust: {e}");
            None
        }
    });
    let builder = match pinned {
        Some(der) => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedCertVerifier {
                fingerprint: sha256(&der),
            })),
        None => builder.with_root_certificates(SYSTEM_ROOTS.clone()),
    };
    let mut config = match client.map(load_client_identity) {
        Some(Ok((chain, key))) => match builder.clone().with_client_auth_cert(chain, key) {
            Ok(c) => c,
            Err(e) => {
                log::error!("Failed to use client certificate for {base_url}: {e}");
                builder.with_no_client_auth()
            }
        },
        Some(Err(e)) => {
            log::error!("Failed to load PKCS#12 client certificate for {base_url}: {e}");
            builder.with_no_client_auth()
        }
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    config
}

/// Same as `tls_config`, but without ALPN h2 (WebSockets require HTTP/1.1).
pub fn tls_config_http1(repository: &Repository, base_url: &str) -> ClientConfig {
    let mut c = tls_config(repository, base_url);
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    c
}

fn load_client_identity(
    c: &ClientCertificate,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let data = crate::util::base64_decode_lenient(&c.p12_base64).context("invalid base64")?;
    let ks = p12_keystore::KeyStore::from_pkcs12(
        &data,
        &c.password,
        p12_keystore::Pkcs12ImportPolicy::Relaxed,
    )
    .map_err(|e| anyhow!("{e:?}"))?;
    let (_, chain) = ks
        .private_key_chain()
        .ok_or_else(|| anyhow!("no private key in PKCS#12 file"))?;
    let certs = chain
        .certs()
        .iter()
        .map(|c| CertificateDer::from(c.as_der().to_vec()))
        .collect();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(chain.key().as_der().to_vec()));
    Ok((certs, key))
}

/// Trusts only the exact pinned certificate (by SHA-256 fingerprint). Hostname is not verified,
/// but the certificate's validity period and handshake signatures are.
#[derive(Debug)]
struct PinnedCertVerifier {
    fingerprint: Vec<u8>,
}

impl ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = sha256(end_entity);
        if fp != self.fingerprint {
            return Err(rustls::Error::General(format!(
                "Certificate fingerprint mismatch. Expected: {}, Got: {}",
                format_fingerprint(&self.fingerprint),
                format_fingerprint(&fp)
            )));
        }
        let info =
            CertInfo::from_der(end_entity).map_err(|e| rustls::Error::General(e.to_string()))?;
        let now = now.as_secs() as i64;
        if now < info.not_before {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidYet,
            ));
        }
        if now > info.not_after {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::Expired,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &PROVIDER.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &PROVIDER.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        PROVIDER
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Accepts any certificate, but records the leaf. Used to show certificate details before trusting.
#[derive(Debug)]
struct CapturingVerifier {
    captured: parking_lot::Mutex<Option<Vec<u8>>>,
}

impl ServerCertVerifier for CapturingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.captured.lock() = Some(end_entity.to_vec());
        Err(rustls::Error::General(
            "Certificate captured for inspection".into(),
        ))
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        PROVIDER
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Fetches the server's leaf certificate (DER) without trusting it.
pub async fn fetch_server_certificate(base_url: &str) -> Option<Vec<u8>> {
    let url = url::Url::parse(base_url).ok()?;
    let host = url.host_str()?.to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    let verifier = Arc::new(CapturingVerifier {
        captured: parking_lot::Mutex::new(None),
    });
    let config = ClientConfig::builder_with_provider(PROVIDER.clone())
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let server_name = ServerName::try_from(host.clone()).ok()?;
    let fut = async {
        let tcp = tokio::net::TcpStream::connect((host.as_str(), port))
            .await
            .ok()?;
        let _ = connector.connect(server_name, tcp).await;
        Some(())
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), fut).await;
    let cert = verifier.captured.lock().take();
    if cert.is_none() {
        log::warn!("Failed to fetch certificate from {base_url}");
    }
    cert
}

/// Returns true if an error looks like a TLS certificate validation failure.
pub fn is_certificate_error(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        let s = c.to_string().to_lowercase();
        s.contains("invalid peer certificate")
            || s.contains("unknownissuer")
            || s.contains("certificate")
                && (s.contains("unknown")
                    || s.contains("expired")
                    || s.contains("not valid")
                    || s.contains("self"))
            || s.contains("badsignature")
    })
}

pub fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

pub fn format_fingerprint(fp: &[u8]) -> String {
    fp.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn calculate_fingerprint(der: &[u8]) -> String {
    format_fingerprint(&sha256(der))
}

/// Parses the first certificate in a PEM string into DER.
pub fn parse_pem_certificate(pem: &str) -> Result<Vec<u8>> {
    let begin = "-----BEGIN CERTIFICATE-----";
    let end = "-----END CERTIFICATE-----";
    let start = pem
        .find(begin)
        .ok_or_else(|| anyhow!("no certificate found"))?
        + begin.len();
    let stop = pem[start..]
        .find(end)
        .ok_or_else(|| anyhow!("unterminated certificate"))?
        + start;
    let der = crate::util::base64_decode_lenient(&pem[start..stop])
        .ok_or_else(|| anyhow!("invalid base64"))?;
    CertInfo::from_der(&der)?;
    Ok(der)
}

pub fn encode_certificate_to_pem(der: &[u8]) -> String {
    let b64 = crate::util::base64_encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap());
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----");
    out
}

/// Parses a PKCS#12 file with its password, returning the first certificate (DER).
pub fn parse_pkcs12_certificate(p12: &[u8], password: &str) -> Result<Vec<u8>> {
    let ks = p12_keystore::KeyStore::from_pkcs12(
        p12,
        password,
        p12_keystore::Pkcs12ImportPolicy::Relaxed,
    )
    .map_err(|e| anyhow!("{e:?}"))?;
    if let Some((_, chain)) = ks.private_key_chain()
        && let Some(c) = chain.certs().first()
    {
        return Ok(c.as_der().to_vec());
    }
    for (_, entry) in ks.entries() {
        if let p12_keystore::KeyStoreEntry::Certificate(c) = entry {
            return Ok(c.as_der().to_vec());
        }
    }
    Err(anyhow!("no certificate in PKCS#12 file"))
}

/// Human-readable certificate details
#[derive(Debug, Clone)]
pub struct CertInfo {
    pub subject: String,
    pub issuer: String,
    pub not_before: i64,
    pub not_after: i64,
    pub fingerprint: String,
}

impl CertInfo {
    pub fn from_der(der: &[u8]) -> Result<Self> {
        let (_, cert) = x509_parser::parse_x509_certificate(der)
            .map_err(|e| anyhow!("invalid certificate: {e}"))?;
        Ok(Self {
            subject: rfc2253(cert.subject()),
            issuer: rfc2253(cert.issuer()),
            not_before: cert.validity().not_before.timestamp(),
            not_after: cert.validity().not_after.timestamp(),
            fingerprint: calculate_fingerprint(der),
        })
    }

    pub fn is_valid_now(&self) -> bool {
        let now = crate::util::now_secs();
        self.not_before < now && now < self.not_after
    }

    pub fn subject_cn(&self) -> String {
        common_name(&self.subject)
    }

    pub fn issuer_cn(&self) -> String {
        common_name(&self.issuer)
    }
}

fn rfc2253(name: &x509_parser::x509::X509Name) -> String {
    // x509-parser renders as "C=US, O=..., CN=..."; RFC 2253 is reversed and comma separated
    let parts: Vec<String> = name
        .iter_rdn()
        .map(|rdn| {
            rdn.iter()
                .map(|atv| {
                    let key = x509_parser::objects::oid2abbrev(
                        atv.attr_type(),
                        x509_parser::objects::oid_registry(),
                    )
                    .map(String::from)
                    .unwrap_or_else(|_| atv.attr_type().to_id_string());
                    let val = atv
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|_| hex::encode(atv.attr_value().data));
                    format!("{key}={val}")
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect();
    parts.into_iter().rev().collect::<Vec<_>>().join(",")
}

pub fn common_name(dn: &str) -> String {
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"CN=([^,]+)").unwrap());
    RE.captures(dn)
        .map(|c| c[1].to_string())
        .unwrap_or_else(|| dn.to_string())
}

/// "MMM dd, yyyy"
pub fn format_cert_date(ts: i64) -> String {
    crate::util::local_time(ts).format("%b %d, %Y").to_string()
}
