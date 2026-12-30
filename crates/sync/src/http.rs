use crate::{Error, Request, Response, Result, Transport};
use std::{io::Read, sync::Arc, time::Duration};

/// More than the largest attachment.
const MAX_ANSWER: u64 = 32 << 20;

pub struct Http {
    client: reqwest::blocking::Client,
    base: String,
}

/// https only, except for a server on this machine.
pub fn check_url(url: &str) -> Result<String> {
    let bad = |why| Err(Error::Address(why));
    let Ok(parsed) = reqwest::Url::parse(url.trim()) else { return bad("the server address is not valid") };
    let host = parsed.host_str().unwrap_or_default();
    let ip = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>();
    // The second one is the computer that runs an Android emulator.
    let local =
        host == "localhost" || ip.is_ok_and(|ip| ip.is_loopback()) || (cfg!(debug_assertions) && host == "10.0.2.2");
    if !(parsed.scheme() == "https" || (parsed.scheme() == "http" && local)) {
        return bad("the server address must start with https://");
    }
    let extra = parsed.query().is_some() || parsed.fragment().is_some() || parsed.path() != "/";
    if extra || !parsed.username().is_empty() || parsed.password().is_some() {
        return bad("the server address must be only a host name");
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

/// The same roots on every platform, so that a certificate installed on a device cannot read along.
pub(crate) fn tls() -> Result<rustls::ClientConfig> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions();
    let builder = builder.map_err(|_| Error::Address("TLS could not be set up"))?;
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

impl Http {
    pub fn new(url: &str) -> Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .tls_backend_preconfigured(tls()?)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| Error::Address("the HTTP client could not be set up"))?;
        Ok(Self { client, base: check_url(url)? })
    }
    pub fn base(&self) -> &str {
        &self.base
    }
}

/// Names and values of the headers in section 8.2.
pub(crate) fn headers(r: &Request) -> Vec<(&'static str, String)> {
    let mut out = r.signature.as_ref().map_or_else(Vec::new, signature_headers);
    // The server checks the signature of a file before it reads the file.
    if r.method == "PUT" && r.path.contains("/blobs/") {
        out.push(("hl-body", hex::encode(hl_crypto::sha256(&r.body))));
    }
    out
}
/// Also for the chat, whose requests the SDK of the AI service sends.
pub fn signature_headers(s: &crate::Signature) -> Vec<(&'static str, String)> {
    vec![
        ("hl-account", hex::encode(s.account)),
        ("hl-key", hex::encode(s.key)),
        ("hl-time", s.time.to_string()),
        ("hl-nonce", hex::encode(s.nonce)),
        ("hl-signature", hex::encode(s.signature)),
    ]
}

/// A file may take long on a slow connection. Everything else is short.
fn time_limit(r: &Request) -> Duration {
    match r.method {
        "PUT" if r.path.contains("/blobs/") => Duration::from_secs(60 + r.body.len() as u64 / (32 << 10)),
        "GET" if r.path.contains("/blobs/") => Duration::from_secs(600),
        _ => Duration::from_secs(120),
    }
}

impl Transport for Http {
    fn send(&self, r: &Request) -> Result<Response> {
        let method = reqwest::Method::from_bytes(r.method.as_bytes()).map_err(|_| Error::Malformed)?;
        let mut call = self.client.request(method, format!("{}{}", self.base, r.path)).body(r.body.clone());
        call = call.timeout(time_limit(r));
        for (name, value) in headers(r) {
            call = call.header(name, value);
        }
        let answer = call.send().map_err(|_| Error::Offline)?;
        let status = answer.status().as_u16();
        let mut body = Vec::new();
        answer.take(MAX_ANSWER + 1).read_to_end(&mut body).map_err(|_| Error::Offline)?;
        if body.len() as u64 > MAX_ANSWER {
            return Err(Error::Malformed);
        }
        Ok(Response { status, body })
    }
}

#[cfg(test)]
mod tests {
    use super::check_url;
    #[test]
    fn addresses() {
        for good in
            ["https://a.example", "https://a.example/", "http://localhost:80", "http://127.0.0.1:1", "http://[::1]:1"]
        {
            assert!(check_url(good).is_ok(), "{good}");
        }
        for bad in [
            "http://a.example",
            "ftp://localhost",
            "a.example",
            "https://u:p@a.example",
            "https://a.example/x",
            "https://a.example/?a",
            "http://127.0.0.1.example",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }
}
