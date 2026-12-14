//! MQTT TLS configuration. Certificate exceptions are explicit and confined
//! to literal loopback brokers. Even there the peer must sign the handshake.
use rumqttc::Transport;
use rustls::{
    ClientConfig, DigitallySignedStruct, Error, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{self, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde_json::Value;
use std::{net::IpAddr, sync::Arc};

#[derive(Debug)]
struct LoopbackCertificateException(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for LoopbackCertificateException {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if matches!(server_name,ServerName::IpAddress(ip) if IpAddr::from(*ip).is_loopback()) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::General(
                "MQTT certificate exception requires loopback".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls12_signature(message, cert, signature, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls13_signature(message, cert, signature, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

fn roots(ca: &str) -> Option<RootCertStore> {
    let mut roots = RootCertStore::empty();
    if ca.is_empty() {
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    } else {
        for cert in rustls_pemfile::certs(&mut ca.as_bytes()) {
            roots.add(cert.ok()?).ok()?;
        }
    }
    (!roots.is_empty()).then_some(roots)
}

pub(super) fn transport(connection: &Value) -> Option<Transport> {
    let tls = &connection["tls"];
    let provider = crypto::aws_lc_rs::default_provider();
    let algorithms = provider.signature_verification_algorithms;
    let builder = ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .ok()?;
    let builder = if tls["ignoreCertificateErrors"] == true {
        if !connection["host"]
            .as_str()?
            .parse::<IpAddr>()
            .ok()?
            .is_loopback()
        {
            return None;
        }
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(LoopbackCertificateException(algorithms)))
    } else {
        builder.with_root_certificates(roots(tls["ca"].as_str().unwrap_or_default())?)
    };
    let auth = &connection["authentication"]["clientCertificate"];
    let config = if auth["enabled"] == true {
        let certs = rustls_pemfile::certs(&mut auth["certificate"].as_str()?.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let key = rustls_pemfile::private_key(&mut auth["key"].as_str()?.as_bytes()).ok()??;
        builder.with_client_auth_cert(certs, key).ok()?
    } else {
        builder.with_no_client_auth()
    };
    Some(Transport::tls_with_config(config.into()))
}
