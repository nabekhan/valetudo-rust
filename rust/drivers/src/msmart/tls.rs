//! Per-SNI certificates issued from a host-provided local CA.
use super::*;
use rcgen::{
    Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, PKCS_RSA_SHA256,
};
use rustls::{
    crypto::aws_lc_rs,
    pki_types::PrivatePkcs8KeyDer,
    server::{ClientHello, ResolvesServerCert},
    sign::CertifiedKey,
};
use std::collections::HashMap;
use time::OffsetDateTime;
type Cached = HashMap<String, (OffsetDateTime, Arc<CertifiedKey>)>;
struct Resolver {
    ca: Certificate,
    key: KeyPair,
    cache: Mutex<Cached>,
}
impl std::fmt::Debug for Resolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MSmartResolver").finish_non_exhaustive()
    }
}
impl Resolver {
    fn issue(
        &self,
        host: &str,
        now: OffsetDateTime,
    ) -> Option<(OffsetDateTime, Arc<CertifiedKey>)> {
        let mut params = CertificateParams::new(vec![host.into()]).ok()?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        params.distinguished_name.push(DnType::CommonName, host);
        params.not_before = now - time::Duration::DAY;
        let expiry = now
            .replace_year(now.year() + 30)
            .unwrap_or(now + time::Duration::days(10958));
        params.not_after = expiry;
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![
            KeyUsagePurpose::DigitalSignature,
            KeyUsagePurpose::KeyEncipherment,
        ];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let mut serial = rand::random::<[u8; 20]>();
        serial[0] = 1;
        params.serial_number = Some(serial.to_vec().into());
        let key = KeyPair::generate_for(&PKCS_RSA_SHA256).ok()?;
        let cert = params.signed_by(&key, &self.ca, &self.key).ok()?;
        let der = PrivatePkcs8KeyDer::from(key.serialize_der());
        let signed = CertifiedKey::from_der(
            vec![cert.der().clone()],
            der.into(),
            &aws_lc_rs::default_provider(),
        )
        .ok()?;
        Some((expiry, Arc::new(signed)))
    }
}
impl ResolvesServerCert for Resolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let host = hello.server_name()?;
        let now = OffsetDateTime::now_utc();
        let mut cache = self.cache.lock().ok()?;
        if let Some((expires, cert)) = cache.get(host)
            && *expires > now + time::Duration::MINUTE
        {
            return Some(cert.clone());
        }
        let (expiry, cert) = self.issue(host, now)?;
        if cache.len() >= 64 {
            cache.clear()
        }
        cache.insert(host.to_owned(), (expiry, cert.clone()));
        Some(cert)
    }
}
/// Construct once and share across both listeners. No files are accessed.
pub fn local_tls(ca_pem: &str, key_pem: &str) -> std::io::Result<Arc<rustls::ServerConfig>> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    // Verify the supplied pair before reconstructing the issuer's subject.
    let cert = CertificateDer::from_pem_slice(ca_pem.as_bytes()).map_err(std::io::Error::other)?;
    let private =
        PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).map_err(std::io::Error::other)?;
    CertifiedKey::from_der(vec![cert], private, &aws_lc_rs::default_provider())
        .map_err(std::io::Error::other)?;
    let key = KeyPair::from_pem(key_pem).map_err(std::io::Error::other)?;
    let params = CertificateParams::from_ca_cert_pem(ca_pem).map_err(std::io::Error::other)?;
    let now = OffsetDateTime::now_utc();
    if !matches!(params.is_ca, IsCa::Ca(_))
        || (!params.key_usages.is_empty()
            && !params.key_usages.contains(&KeyUsagePurpose::KeyCertSign))
        || !(params.not_before..=params.not_after).contains(&now)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "expected a currently valid certificate authority with signing permission",
        ));
    }
    let ca = params.self_signed(&key).map_err(std::io::Error::other)?;
    let resolver = Resolver {
        ca,
        key,
        cache: Mutex::default(),
    };
    Ok(Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(std::io::Error::other)?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(resolver)),
    ))
}

impl Registration {
    /// Create a disposable client identity independent of the signing key.
    /// The local broker does not require mutual TLS.
    pub fn generate() -> std::io::Result<Self> {
        let key = KeyPair::generate_for(&PKCS_RSA_SHA256).map_err(std::io::Error::other)?;
        let mut params = CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(DnType::CommonName, "valetudo");
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cert = params.self_signed(&key).map_err(std::io::Error::other)?;
        Ok(Self {
            certificate_pem: cert.pem(),
            private_key: key.serialize_pem(),
        })
    }
}
