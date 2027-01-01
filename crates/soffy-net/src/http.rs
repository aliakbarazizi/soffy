//! The one place that decides how the app speaks HTTPS.

use std::sync::Arc;
use std::time::Duration;

/// Certificates are checked against the roots shipped with the app and the
/// cryptography is `ring`: the same on every system, Android included, with
/// nothing to set up per platform. Proxies from the environment are ignored.
pub(crate) fn client(follow_redirects: bool, timeout: Duration) -> reqwest::Client {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    // rustls marks `ring` deprecated for lacking post-quantum key exchange.
    // Its replacement, aws-lc, needs a C toolchain per Android target; Google
    // and GitHub still accept what `ring` offers.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .expect("ring supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();

    let redirects = if follow_redirects {
        reqwest::redirect::Policy::limited(10)
    } else {
        reqwest::redirect::Policy::none()
    };
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .user_agent("soffy")
        .redirect(redirects)
        .timeout(timeout)
        .no_proxy()
        .build()
        .expect("a fixed client configuration always builds")
}
