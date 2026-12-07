//! The relay's TLS certificate, reloadable without a restart.
//!
//! certbot renews the relay's certificate on disk 30 days before it expires.
//! A certificate built into the rustls [`ServerConfig`] at start would stay in
//! memory until the process restarted, so every renewal meant a restart and
//! every relayed session dropped. Instead the config holds a
//! [`ReloadableCert`], a certificate resolver that hands each new handshake
//! the current certificate. [`ReloadableCert::reload`] reads the files again
//! and swaps the certificate in place: new handshakes, WebSocket and QUIC
//! alike, get the renewed certificate, and sessions already open keep theirs.
//!
//! A reload that cannot read the files, parse them, or match the key to the
//! certificate changes nothing: the relay keeps serving the certificate it
//! has, and the error says why.
//!
//! [`ServerConfig`]: rustls::ServerConfig

use std::fmt;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

/// The certificate the relay serves, read from `cert_path` and `key_path`
/// and swapped in place by [`reload`](Self::reload).
pub struct ReloadableCert {
    cert_path: PathBuf,
    key_path: PathBuf,
    provider: Arc<CryptoProvider>,
    current: RwLock<Arc<CertifiedKey>>,
}

impl ReloadableCert {
    /// Read the certificate chain and key and check that they belong
    /// together. Fails when either cannot be read or parsed, or when the key
    /// is not the certificate's.
    pub fn load(
        cert_path: &Path,
        key_path: &Path,
        provider: Arc<CryptoProvider>,
    ) -> Result<Self, String> {
        let current = read_certified_key(cert_path, key_path, &provider)?;
        Ok(Self {
            cert_path: cert_path.to_path_buf(),
            key_path: key_path.to_path_buf(),
            provider,
            current: RwLock::new(Arc::new(current)),
        })
    }

    /// Read the files again and serve what they hold from the next
    /// handshake on. On any error the current certificate stays in place.
    pub fn reload(&self) -> Result<(), String> {
        let next = read_certified_key(&self.cert_path, &self.key_path, &self.provider)?;
        let mut current = self
            .current
            .write()
            .map_err(|_| "certificate lock poisoned".to_string())?;
        *current = Arc::new(next);
        Ok(())
    }

    /// The certificate the next handshake will get.
    pub fn current(&self) -> Arc<CertifiedKey> {
        match self.current.read() {
            Ok(guard) => Arc::clone(&guard),
            // A writer only panics between taking the lock and storing a
            // fully built key, so the value behind a poisoned lock is still
            // a complete certificate.
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    /// Paths the certificate is read from, for log lines.
    pub fn paths(&self) -> (&Path, &Path) {
        (&self.cert_path, &self.key_path)
    }
}

impl ResolvesServerCert for ReloadableCert {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.current())
    }
}

impl fmt::Debug for ReloadableCert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReloadableCert")
            .field("cert_path", &self.cert_path)
            .field("key_path", &self.key_path)
            .finish_non_exhaustive()
    }
}

fn read_certified_key(
    cert_path: &Path,
    key_path: &Path,
    provider: &CryptoProvider,
) -> Result<CertifiedKey, String> {
    let certs = load_certs(cert_path)?;
    if certs.is_empty() {
        return Err(format!(
            "no certificates found in '{}' (expected at least one PEM CERTIFICATE block)",
            cert_path.display()
        ));
    }
    let key = load_key(key_path)?;
    // from_der checks the key against the certificate's public key, so a
    // renewal that has written one file but not yet the other is refused
    // rather than served.
    CertifiedKey::from_der(certs, key, provider).map_err(|e| {
        format!(
            "certificate '{}' and key '{}' do not form a usable pair: {e}",
            cert_path.display(),
            key_path.display()
        )
    })
}

/// Read all PEM-encoded CERTIFICATE blocks from `path`.
pub fn load_certs(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    let file = File::open(path).map_err(|e| format!("open cert file '{}': {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("parse cert PEM '{}': {e}", path.display()))
}

/// Read the first PEM-encoded private key block from `path`. Accepts
/// PKCS#8, RSA-only, or SEC1 EC key formats (rustls-pemfile coverage).
pub fn load_key(path: &Path) -> Result<PrivateKeyDer<'static>, String> {
    let file = File::open(path).map_err(|e| format!("open key file '{}': {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    rustls_pemfile::private_key(&mut reader)
        .map_err(|e| format!("parse key PEM '{}': {e}", path.display()))?
        .ok_or_else(|| {
            format!(
                "no private key found in '{}' (expected PKCS#8, RSA, or SEC1 PEM block)",
                path.display()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rcgen::{CertificateParams, KeyPair};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn provider() -> Arc<CryptoProvider> {
        Arc::new(rustls::crypto::ring::default_provider())
    }

    struct Pair {
        cert_pem: String,
        key_pem: String,
        der: CertificateDer<'static>,
    }

    fn pair() -> Pair {
        let key = KeyPair::generate().expect("rcgen key");
        let cert = CertificateParams::new(vec!["localhost".to_string()])
            .expect("rcgen params")
            .self_signed(&key)
            .expect("self-sign");
        Pair {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
            der: cert.der().clone(),
        }
    }

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "goat-relay-certreload-{}-{}",
                std::process::id(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).expect("mkdir");
            Self(p)
        }
        fn cert(&self) -> PathBuf {
            self.0.join("cert.pem")
        }
        fn key(&self) -> PathBuf {
            self.0.join("key.pem")
        }
        fn write(&self, cert_pem: &str, key_pem: &str) {
            File::create(self.cert())
                .and_then(|mut f| f.write_all(cert_pem.as_bytes()))
                .expect("write cert");
            File::create(self.key())
                .and_then(|mut f| f.write_all(key_pem.as_bytes()))
                .expect("write key");
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn served(c: &ReloadableCert) -> CertificateDer<'static> {
        c.current().cert[0].clone()
    }

    #[test]
    fn reload_serves_the_renewed_certificate() {
        let dir = Dir::new();
        let (old, renewed) = (pair(), pair());
        dir.write(&old.cert_pem, &old.key_pem);
        let c = ReloadableCert::load(&dir.cert(), &dir.key(), provider()).expect("load");
        assert_eq!(served(&c), old.der);

        dir.write(&renewed.cert_pem, &renewed.key_pem);
        c.reload().expect("reload");
        assert_eq!(served(&c), renewed.der);
    }

    #[test]
    fn a_reload_that_cannot_parse_keeps_the_current_certificate() {
        let dir = Dir::new();
        let old = pair();
        dir.write(&old.cert_pem, &old.key_pem);
        let c = ReloadableCert::load(&dir.cert(), &dir.key(), provider()).expect("load");

        dir.write("not a certificate\n", &old.key_pem);
        let err = c.reload().expect_err("garbage must not load");
        assert!(err.contains("no certificates found"), "{err}");
        assert_eq!(served(&c), old.der);
    }

    #[test]
    fn a_key_that_is_not_the_certificates_is_refused_and_the_current_one_kept() {
        // A renewal caught between writing the new certificate and the new
        // key: serving that pair would fail every handshake.
        let dir = Dir::new();
        let (old, renewed) = (pair(), pair());
        dir.write(&old.cert_pem, &old.key_pem);
        let c = ReloadableCert::load(&dir.cert(), &dir.key(), provider()).expect("load");

        dir.write(&renewed.cert_pem, &old.key_pem);
        let err = c.reload().expect_err("mismatched pair must not load");
        assert!(err.contains("do not form a usable pair"), "{err}");
        assert_eq!(served(&c), old.der);
    }

    #[test]
    fn a_missing_file_fails_load() {
        let dir = Dir::new();
        let err = ReloadableCert::load(&dir.cert(), &dir.key(), provider()).expect_err("missing");
        assert!(err.contains("open cert file"), "{err}");
    }

    /// End to end over real TLS: a session opened before the reload keeps
    /// working after it, and a handshake made after it gets the renewed
    /// certificate.
    #[tokio::test(flavor = "current_thread")]
    async fn an_open_session_survives_a_reload_and_new_handshakes_get_the_renewal() {
        // The relay runs one runtime per core and spawns locally; so does
        // this test.
        tokio::task::LocalSet::new()
            .run_until(open_session_survives_reload())
            .await;
    }

    async fn open_session_survives_reload() {
        let dir = Dir::new();
        let (old, renewed) = (pair(), pair());
        dir.write(&old.cert_pem, &old.key_pem);
        let certs =
            Arc::new(ReloadableCert::load(&dir.cert(), &dir.key(), provider()).expect("load"));

        let server = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("tls13")
            .with_no_client_auth()
            .with_cert_resolver(certs.clone());
        let acceptor = TlsAcceptor::from(Arc::new(server));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        // Echo server: every accepted connection echoes what it reads.
        tokio::task::spawn_local(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                tokio::task::spawn_local(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = [0u8; 64];
                    while let Ok(n) = tls.read(&mut buf).await {
                        if n == 0 || tls.write_all(&buf[..n]).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });

        let mut roots = rustls::RootCertStore::empty();
        roots.add(old.der.clone()).expect("trust old");
        roots.add(renewed.der.clone()).expect("trust renewed");
        let mut client = rustls::ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("tls13")
            .with_root_certificates(roots)
            .with_no_client_auth();
        // Every connection makes a full handshake. A resumed TLS 1.3
        // session sends no certificate: it reuses the one its first
        // handshake checked, which is still valid during renewal.
        client.resumption = rustls::client::Resumption::disabled();
        let connector = TlsConnector::from(Arc::new(client));
        let name = rustls::pki_types::ServerName::try_from("localhost").expect("name");

        let connect = || async {
            let tcp = TcpStream::connect(addr).await.expect("connect");
            connector
                .connect(name.clone(), tcp)
                .await
                .expect("handshake")
        };
        let peer_cert = |s: &tokio_rustls::client::TlsStream<TcpStream>| {
            s.get_ref().1.peer_certificates().expect("peer certs")[0].clone()
        };
        async fn echo(s: &mut tokio_rustls::client::TlsStream<TcpStream>, msg: &[u8]) -> Vec<u8> {
            s.write_all(msg).await.expect("write");
            let mut buf = vec![0u8; msg.len()];
            s.read_exact(&mut buf).await.expect("read");
            buf
        }

        let mut before = connect().await;
        assert_eq!(
            peer_cert(&before),
            old.der,
            "first handshake gets the current certificate"
        );
        assert_eq!(echo(&mut before, b"before").await, b"before");

        dir.write(&renewed.cert_pem, &renewed.key_pem);
        certs.reload().expect("reload");

        assert_eq!(
            echo(&mut before, b"still open").await,
            b"still open",
            "the session opened before the reload still carries traffic"
        );
        let after = connect().await;
        assert_eq!(
            peer_cert(&after),
            renewed.der,
            "a new handshake gets the renewed certificate"
        );
    }
}
