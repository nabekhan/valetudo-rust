//! An operator supplies a local, immutable release pin at startup. HTTP clients
//! can approve it, but cannot supply an executable path, URL or digest.
use super::Reply;
use crate::Error;
use axum::{body::Body, http::Uri};
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::NamedTempFile;
use tokio::{net::TcpStream, task::JoinSet};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore, pki_types::ServerName},
};
use tokio_util::io::ReaderStream;
use valetudo_services::updater::{Failure, Staged};

const BUILD_ID: &str = concat!("Valetudo-Rust-Release:", env!("CARGO_PKG_VERSION"), "\0");
pub(super) const LIMIT: u64 = 128 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    target: PathBuf,
    source: String,
    version: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    version: String,
    sha256sums: std::collections::BTreeMap<String, String>,
}

impl Release {
    fn select(self, dir: &Path, exe: &Path, variant: &str) -> Result<Policy, Error> {
        let name = format!("valetudo-{variant}");
        let digest = self
            .sha256sums
            .get(&name)
            .ok_or("No compatible native release")?;
        let source = dir.join(name);
        Ok(Policy {
            target: exe.to_owned(),
            source: source.to_str().ok_or("Non-UTF8 package path")?.to_owned(),
            version: self.version,
            sha256: digest.clone(),
        })
    }
}

fn variant() -> Result<&'static str, Error> {
    match (
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(feature = "universal"),
    ) {
        ("linux", "aarch64", true) => Ok("aarch64"),
        ("linux", "arm", true) if cfg!(feature = "low-memory") => Ok("armv7-lowmem"),
        ("linux", "arm", true) => Ok("armv7"),
        _ => Err("No native feed for this platform or vendor subset".into()),
    }
}

#[derive(Clone)]
enum Source {
    File(PathBuf),
    Https(Uri),
}

#[derive(Clone)]
pub(crate) struct Install {
    target: PathBuf,
    source: Source,
    pub(super) version: String,
    pub(super) sha256: String,
    #[cfg(unix)]
    identity: (u64, u64),
}

fn protected_file(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("Expected a regular file, not a link"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o022 != 0 {
            return Err(io::Error::other(
                "Update policy and executable must not be group/world writable",
            ));
        }
    }
    Ok(metadata)
}

impl Install {
    pub(crate) fn from_env() -> Result<Option<Self>, Error> {
        let Some(path) = std::env::var_os("VALETUDO_RUST_UPDATE") else {
            return Ok(None);
        };
        Self::load(&PathBuf::from(path), &std::env::current_exe()?).map(Some)
    }

    pub(crate) fn load(path: &Path, exe: &Path) -> Result<Self, Error> {
        if !path.is_absolute() || protected_file(path)?.len() > 16_384 {
            return Err("Invalid VALETUDO_RUST_UPDATE descriptor".into());
        }
        let input = File::open(path)?.take(16_384);
        let policy = if path
            .file_name()
            .is_some_and(|name| name == "valetudo-release.json")
        {
            let release: Release = serde_json::from_reader(input)?;
            release.select(
                path.parent().ok_or("Missing release directory")?,
                exe,
                variant()?,
            )?
        } else {
            serde_json::from_reader(input)?
        };
        Self::new(policy, exe)
    }

    fn new(policy: Policy, exe: &Path) -> Result<Self, Error> {
        let Policy {
            target,
            source,
            version,
            sha256,
        } = policy;
        if !target.is_absolute() || target.canonicalize()? != exe.canonicalize()? {
            return Err("Update target must be the running executable".into());
        }
        let metadata = protected_file(&target)?;
        if version.is_empty()
            || version.len() > 100
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b))
            || sha256.len() != 64
            || !sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Expected a release version and a SHA-256 pin".into());
        }
        let source = if Path::new(&source).is_absolute() {
            Source::File(source.into())
        } else {
            let uri: Uri = source.parse()?;
            if uri.scheme_str() != Some("https")
                || uri.host().is_none()
                || uri.authority().is_some_and(|a| a.as_str().contains('@'))
            {
                return Err("Update source must be an absolute file or HTTPS URL".into());
            }
            Source::Https(uri)
        };
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            if metadata.mode() & 0o111 == 0 || metadata.mode() & 0o6000 != 0 {
                return Err("Invalid executable permissions".into());
            }
            (metadata.dev(), metadata.ino())
        };
        #[cfg(not(unix))]
        let _ = metadata;
        Ok(Self {
            target: target.canonicalize()?,
            source,
            version,
            sha256: sha256.to_ascii_lowercase(),
            #[cfg(unix)]
            identity,
        })
    }

    pub(super) async fn fetch(&self) -> Option<Reply> {
        match &self.source {
            Source::File(path) => {
                let metadata = tokio::fs::symlink_metadata(path).await.ok()?;
                if !metadata.is_file() || metadata.len() > LIMIT {
                    return None;
                }
                let file = tokio::fs::File::open(path).await.ok()?;
                Some(Reply {
                    length: Some(metadata.len()),
                    body: Body::from_stream(ReaderStream::new(file)),
                    _connection: JoinSet::new(),
                })
            }
            Source::Https(uri) => {
                let roots =
                    RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                Self::https(uri, roots).await
            }
        }
    }

    async fn https(uri: &Uri, roots: RootCertStore) -> Option<Reply> {
        let client = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .ok()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let host = uri.host()?.trim_matches(['[', ']']);
        let remote = ServerName::try_from(host.to_owned()).ok()?;
        let socket = TcpStream::connect((host, uri.port_u16().unwrap_or(443)))
            .await
            .ok()?;
        let tls = TlsConnector::from(Arc::new(client))
            .connect(remote, socket)
            .await
            .ok()?;
        super::get_stream(uri, tls).await
    }

    fn backup(&self) -> PathBuf {
        let mut path = self.target.as_os_str().to_owned();
        path.push(".previous");
        path.into()
    }

    fn original(&self) -> io::Result<fs::Metadata> {
        let metadata = protected_file(&self.target)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if self.identity != (metadata.dev(), metadata.ino()) {
                return Err(io::Error::other("Executable changed since startup"));
            }
        }
        Ok(metadata)
    }

    pub(super) fn prepare(&self, staged: Staged) -> Result<NamedTempFile, Failure> {
        let mut tmp = NamedTempFile::new_in(self.target.parent().ok_or_else(Failure::apply)?)
            .map_err(|_| Failure::apply())?;
        staged.copy_pinned_to(&mut tmp, &self.sha256)?;
        let validate = || -> io::Result<()> {
            let meta = self.original()?;
            let mut current = File::open(&self.target)?;
            let mut candidate = tmp.reopen()?;
            let mut header = [0; 20];
            let mut new_header = [0; 20];
            current.read_exact(&mut header)?;
            candidate.read_exact(&mut new_header)?;
            // ELF class, byte order, executable type and machine must match.
            // The marker is a format check. The administrator's hash is the trust anchor.
            if !header.starts_with(b"\x7fELF")
                || header[..6] != new_header[..6]
                || header[16..] != new_header[16..]
                || !contains(&mut current, BUILD_ID.as_bytes())?
                || !contains(
                    &mut candidate,
                    format!("Valetudo-Rust-Release:{}\0", self.version).as_bytes(),
                )?
            {
                return Err(io::Error::other("Incompatible native release"));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.uid() != candidate.metadata()?.uid() {
                    return Err(io::Error::other("Executable owner mismatch"));
                }
            }
            candidate.set_permissions(meta.permissions())?;
            candidate.sync_all()
        };
        validate().map_err(|_| Failure::apply())?;
        Ok(tmp)
    }

    // The host holds the service lock across this short commit, fencing stale jobs.
    pub(super) fn publish(&self, tmp: NamedTempFile) -> io::Result<()> {
        self.original()?;
        let parent = File::open(
            self.target
                .parent()
                .ok_or_else(|| io::Error::other("Missing binary directory"))?,
        )?;
        let previous = self.backup();
        // Persist both file identities before linking. A separate guard can
        // recover even if the replacement cannot execute.
        let guarded =
            std::env::var_os("VALETUDO_GUARDED_TARGET").as_deref() == Some(self.target.as_os_str());
        if guarded {
            valetudo::Trial::stage(&self.target, tmp.path(), &self.sha256)?;
        }
        if let Err(err) = fs::hard_link(&self.target, &previous) {
            if guarded {
                let _ = valetudo::Trial::pending(&self.target);
            }
            return Err(err);
        }
        if let Err(err) = parent
            .sync_all()
            .and_then(|()| tmp.persist(&self.target).map(|_| ()).map_err(|e| e.error))
        {
            let _ = fs::remove_file(previous);
            if guarded {
                let _ = valetudo::Trial::pending(&self.target);
            }
            return Err(err);
        }
        if let Err(err) = parent.sync_all() {
            fs::rename(previous, &self.target)?;
            parent.sync_all()?;
            return Err(err);
        }
        Ok(())
    }
}

fn contains(file: &mut File, pattern: &[u8]) -> io::Result<bool> {
    file.rewind()?;
    let mut chunk = [0u8; 16384];
    let mut carry = 0;
    loop {
        let read = file.read(&mut chunk[carry..])?;
        if read == 0 {
            return Ok(false);
        }
        let total = carry + read;
        if chunk[..total].windows(pattern.len()).any(|w| w == pattern) {
            return Ok(true);
        }
        carry = total.min(pattern.len() - 1);
        chunk.copy_within(total - carry..total, 0);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    fn target(dir: &Path) -> PathBuf {
        let path = dir.join("valetudo");
        fs::write(&path, b"current").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn policy(path: &Path) -> Policy {
        Policy {
            target: path.to_owned(),
            source: "https://updates.example.invalid/binary".to_string(),
            version: "next".to_string(),
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_string(),
        }
    }

    #[test]
    fn release_index_selects_exact_native_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let path = target(dir.path());
        let feed = serde_json::json!({
            "version": "2027.1.0",
            "sha256sums": {
                "valetudo-armv7": "a".repeat(64),
                "valetudo-armv7-lowmem": "b".repeat(64),
                "valetudo-aarch64": "c".repeat(64),
                "valetudo-armv7.upx": "d".repeat(64)
            }
        });
        let select = |variant| {
            serde_json::from_value::<Release>(feed.clone())
                .unwrap()
                .select(dir.path(), &path, variant)
        };
        for (variant, digest) in [("armv7", "a"), ("armv7-lowmem", "b"), ("aarch64", "c")] {
            let install = Install::new(select(variant).unwrap(), &path).unwrap();
            assert_eq!(install.sha256, digest.repeat(64));
            assert_eq!(install.version, "2027.1.0");
            assert!(
                matches!(install.source, Source::File(file) if file == dir.path().join(format!("valetudo-{variant}")))
            );
        }
        assert!(select("x86_64").is_err());
    }

    #[test]
    fn update_refuses_symlinks_empty_pins_plain_http_and_wrong_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = target(dir.path());
        let link = dir.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(Install::new(policy(&link), &path).is_err());
        let mut input = policy(&path);
        input.sha256.clear();
        assert!(Install::new(input, &path).is_err());
        let mut input = policy(&path);
        input.source = "http://example.invalid".into();
        assert!(Install::new(input, &path).is_err());
        assert!(Install::new(policy(&path), dir.path()).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(Install::new(policy(&path), &path).is_err());
    }

    #[test]
    fn update_preserves_existing_backup_and_rejects_invalid_native_format() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = target(dir.path());
        let install = Install::new(policy(&path), &path).unwrap();
        let mut sample = NamedTempFile::new_in(dir.path()).unwrap();
        sample.write_all(b"abc").unwrap();
        let file = Staged::verify(sample, &install.sha256).unwrap();
        assert!(install.prepare(file).is_err());
        fs::write(install.backup(), b"recovery").unwrap();
        assert!(
            install
                .publish(NamedTempFile::new_in(dir.path()).unwrap())
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"current");
        assert_eq!(fs::read(install.backup()).unwrap(), b"recovery");
        fs::remove_file(install.backup()).unwrap();
        fs::rename(&path, dir.path().join("rotated")).unwrap();
        target(dir.path());
        assert!(
            install
                .publish(NamedTempFile::new_in(dir.path()).unwrap())
                .is_err()
        );
        assert!(!install.backup().exists());
    }

    #[tokio::test]
    async fn update_tls_validates_trust_and_streams_from_pinned_origin() {
        let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key.into())
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}/native", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let server = tokio::spawn(async move {
            assert!(
                acceptor
                    .accept(listener.accept().await.unwrap().0)
                    .await
                    .is_err()
            );
            let mut stream = acceptor
                .accept(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            let mut req = [0; 512];
            let count = stream.read(&mut req).await.unwrap();
            assert!(req[..count].starts_with(b"GET /native HTTP/1.1"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc")
                .await
                .unwrap();
            stream.shutdown().await.unwrap();
        });
        assert!(Install::https(&url, RootCertStore::empty()).await.is_none());
        let reply = Install::https(&url, roots).await.unwrap();
        assert_eq!(reply.body.collect().await.unwrap().to_bytes(), "abc");
        server.await.unwrap();
    }
}
