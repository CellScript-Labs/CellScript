//! Admission of the URLs and network addresses used by downloads that a
//! Registry or a lockfile names.
//!
//! A download URL is data: a public Registry or a committed lockfile can name
//! any host. Every download that carries such a URL takes the same steps here.
//! The URL must be HTTPS without credentials or a fragment. Loopback and
//! private network space is refused unless the selected Registry itself runs
//! on loopback, which is the development exception. The DNS answer is resolved
//! once under its own deadline and must be admitted as a whole, and the client
//! connects only to that answer with redirects and proxies disabled.

use std::io::Read;
use std::net::SocketAddr;
use std::time::Duration;

/// Labels that name the download in every refusal.
pub(crate) const IMMUTABLE_BUNDLE: &str = "immutable bundle";
pub(crate) const LOCKED_SNAPSHOT: &str = "locked Registry snapshot";
pub(crate) const PUBLIC_SNAPSHOT: &str = "public Registry source snapshot";

const DNS_DEADLINE: Duration = Duration::from_secs(30);
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);

pub(crate) fn url_host_is_private_or_local(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>().is_ok_and(address_is_private_or_local)
}

pub(crate) fn address_is_private_or_local(address: std::net::IpAddr) -> bool {
    match address {
        std::net::IpAddr::V4(address) => {
            address.is_loopback()
                || address.is_private()
                || address.is_link_local()
                || address.is_unspecified()
                || address.is_broadcast()
        }
        std::net::IpAddr::V6(address) => address.to_ipv4_mapped().map_or_else(
            || {
                address.is_loopback()
                    || address.is_unspecified()
                    || address.segments()[0] & 0xffc0 == 0xfe80
                    || address.is_unique_local()
            },
            |mapped| address_is_private_or_local(mapped.into()),
        ),
    }
}

pub(crate) fn host_is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(address_is_loopback)
}

fn address_is_loopback(address: std::net::IpAddr) -> bool {
    match address {
        std::net::IpAddr::V4(address) => address.is_loopback(),
        std::net::IpAddr::V6(address) => address.is_loopback() || address.to_ipv4_mapped().is_some_and(|mapped| mapped.is_loopback()),
    }
}

pub(crate) fn registry_is_loopback(registry_origin: &str) -> bool {
    reqwest::Url::parse(registry_origin)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .is_some_and(|host| host_is_loopback(host.trim_start_matches('[').trim_end_matches(']')))
}

fn local_development(registry_origin: &str, host: &str) -> bool {
    registry_is_loopback(registry_origin) && host_is_loopback(host)
}

/// A Registry-supplied or lockfile-pinned download URL must never direct the
/// client at loopback or private network space: the plaintext-HTTP development
/// exemption only applies when the selected Registry itself runs on loopback.
pub(crate) fn validate_download_url(value: &str, registry_origin: &str, label: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(value).map_err(|err| format!("{label} URL is invalid: {err}"))?;
    let host = url.host_str().ok_or_else(|| format!("{label} URL has no host"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let development = local_development(registry_origin, host);
    if url_host_is_private_or_local(host) && !development {
        return Err(format!("{label} URL must not target loopback or private network addresses"));
    }
    if url.scheme() != "https" && !(url.scheme() == "http" && development) {
        return Err(format!("{label} URL must use HTTPS; plaintext HTTP is allowed only for loopback development servers"));
    }
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(format!("{label} URL must not contain credentials or a fragment"));
    }
    Ok(())
}

pub(crate) fn admit_download_addresses(
    url: &reqwest::Url,
    registry_origin: &str,
    addresses: &[SocketAddr],
    label: &str,
) -> Result<(), String> {
    let host = url.host_str().unwrap_or_default().trim_start_matches('[').trim_end_matches(']');
    let development = local_development(registry_origin, host);
    if addresses.is_empty()
        || addresses.iter().any(|address| {
            if development {
                !address_is_loopback(address.ip())
            } else {
                address_is_private_or_local(address.ip())
            }
        })
    {
        return Err(format!("{label} DNS must resolve exclusively to admitted addresses"));
    }
    Ok(())
}

/// Validates the URL, resolves its host once and admits the whole answer.
pub(crate) fn resolve_download_url(
    value: &str,
    registry_origin: &str,
    label: &str,
) -> Result<(reqwest::Url, Vec<SocketAddr>), String> {
    use std::net::ToSocketAddrs;
    validate_download_url(value, registry_origin, label)?;
    let url = reqwest::Url::parse(value).map_err(|err| format!("{label} URL is invalid: {err}"))?;
    let host = url.host_str().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_string();
    let port = url.port_or_known_default().ok_or_else(|| format!("{label} URL has no port"))?;
    let addresses = if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        // Bound DNS separately from the HTTP timeout. Resolve once, validate
        // the complete answer, and install exactly that answer in a fresh
        // client; connection establishment cannot do a second DNS lookup.
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("download-dns".into())
            .spawn(move || {
                let resolved = (host.as_str(), port).to_socket_addrs().map(|items| items.collect::<Vec<_>>());
                let _ = sender.send(resolved);
            })
            .map_err(|err| format!("{label} DNS worker failed: {err}"))?;
        receiver
            .recv_timeout(DNS_DEADLINE)
            .map_err(|err| format!("{label} DNS did not complete: {err}"))?
            .map_err(|err| format!("{label} DNS failed: {err}"))?
    };
    admit_download_addresses(&url, registry_origin, &addresses, label)?;
    Ok((url, addresses))
}

/// A client that connects only to the admitted addresses.
pub(crate) fn download_client(url: &reqwest::Url, addresses: &[SocketAddr], label: &str) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(REQUEST_DEADLINE)
        .redirect(reqwest::redirect::Policy::none())
        // An HTTP proxy could resolve the original hostname independently of
        // our admitted answer. Untrusted downloads use direct transport.
        .no_proxy()
        .resolve_to_addrs(url.host_str().unwrap_or_default(), addresses)
        .build()
        .map_err(|err| format!("{label} HTTP client failed: {err}"))
}

/// Buffer an HTTP response under a hard byte cap. The Content-Length header
/// is checked first, but chunked or absent headers must not bypass the cap,
/// so the body is streamed through `take` and rejected once it overflows.
pub(crate) fn bounded_response_bytes(response: reqwest::blocking::Response, max_bytes: usize, label: &str) -> Result<Vec<u8>, String> {
    if response.content_length().is_some_and(|length| length == 0 || length as usize > max_bytes) {
        return Err(format!("{label} is empty or exceeds {max_bytes} bytes"));
    }
    let mut reader = response.take(max_bytes as u64 + 1);
    let mut buffer = Vec::new();
    reader.read_to_end(&mut buffer).map_err(|err| format!("failed to read {label}: {err}"))?;
    if buffer.is_empty() || buffer.len() > max_bytes {
        return Err(format!("{label} is empty or exceeds {max_bytes} bytes"));
    }
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_require_safe_transport() {
        let registry = "https://api.registry.example";
        for label in [IMMUTABLE_BUNDLE, LOCKED_SNAPSHOT, PUBLIC_SNAPSHOT] {
            assert!(validate_download_url("https://registry.example/snapshot?version=1", registry, label).is_ok());
            assert!(validate_download_url("http://127.0.0.1:8787/snapshot", "http://127.0.0.1:8787", label).is_ok());
            assert!(validate_download_url("http://registry.example/snapshot", registry, label).is_err());
            assert!(validate_download_url("https://user:secret@registry.example/snapshot", registry, label).is_err());
            assert!(validate_download_url("https://registry.example/snapshot#fragment", registry, label).is_err());
            // A public registry, or a lockfile pinned through one, must never
            // direct a download at internal space.
            assert!(validate_download_url("http://127.0.0.1:8787/snapshot", registry, label).is_err());
            assert!(validate_download_url("https://10.1.2.3/snapshot", registry, label).is_err());
            assert!(validate_download_url("https://[fe80::1]/snapshot", registry, label).is_err());
            for host in [
                "[fc00::1]",
                "[fdff::1]",
                "[::ffff:10.1.2.3]",
                "[::ffff:a01:203]",
                "[::ffff:127.0.0.1]",
                "[::ffff:169.254.1.1]",
                "[::ffff:0.0.0.0]",
                "[::ffff:255.255.255.255]",
                "2130706433",
                "0x7f000001",
            ] {
                assert!(validate_download_url(&format!("https://{host}/snapshot"), registry, label).is_err(), "{label} {host}");
            }
            // Selecting a private Registry is not permission for arbitrary
            // private targets; the development exception is loopback at both ends.
            assert!(validate_download_url("https://10.1.2.3/snapshot", "https://10.1.2.4", label).is_err());
            assert!(validate_download_url("https://10.1.2.3/snapshot", "http://127.0.0.1:8787", label).is_err());
            for host in ["127.0.0.1", "[::1]", "[::ffff:127.0.0.1]", "localhost"] {
                assert!(validate_download_url(&format!("http://{host}/snapshot"), "http://localhost:8787", label).is_ok());
            }
            assert!(validate_download_url("https://[2606:4700::1111]/snapshot?signature=123", registry, label).is_ok());
            assert_eq!(
                validate_download_url("http://registry.example/snapshot", registry, label).unwrap_err(),
                format!("{label} URL must use HTTPS; plaintext HTTP is allowed only for loopback development servers")
            );
        }
        assert_eq!(
            validate_download_url("http://registry.example/s", "https://api.registry.example", LOCKED_SNAPSHOT).unwrap_err(),
            "locked Registry snapshot URL must use HTTPS; plaintext HTTP is allowed only for loopback development servers"
        );
        assert_eq!(
            validate_download_url("https://10.1.2.3/s", "https://api.registry.example", PUBLIC_SNAPSHOT).unwrap_err(),
            "public Registry source snapshot URL must not target loopback or private network addresses"
        );
    }

    #[test]
    fn dns_answers_must_all_be_admitted() {
        let url = reqwest::Url::parse("https://cdn.example/snapshot?signature=123").unwrap();
        let registry = "https://api.registry.example";
        let public = "1.1.1.1:443".parse().unwrap();
        assert!(admit_download_addresses(&url, registry, &[public], LOCKED_SNAPSHOT).is_ok());
        assert_eq!(
            admit_download_addresses(&url, registry, &[], LOCKED_SNAPSHOT).unwrap_err(),
            "locked Registry snapshot DNS must resolve exclusively to admitted addresses"
        );
        for private in ["127.0.0.1:443", "10.1.2.3:443", "[fd00::1]:443", "[::ffff:10.1.2.3]:443"] {
            let private = private.parse().unwrap();
            assert!(admit_download_addresses(&url, registry, &[private], LOCKED_SNAPSHOT).is_err());
            assert!(admit_download_addresses(&url, registry, &[public, private], LOCKED_SNAPSHOT).is_err());
        }
        let local = reqwest::Url::parse("http://localhost:8787/snapshot").unwrap();
        assert!(admit_download_addresses(&local, "http://127.0.0.1:8787", &["[::1]:8787".parse().unwrap()], LOCKED_SNAPSHOT).is_ok());
        assert!(admit_download_addresses(&local, "http://127.0.0.1:8787", &[public], LOCKED_SNAPSHOT).is_err());
    }

    #[test]
    fn an_ip_literal_url_needs_no_dns_and_keeps_its_port() {
        let (url, addresses) =
            resolve_download_url("https://1.1.1.1:8443/snapshot", "https://api.registry.example", LOCKED_SNAPSHOT).unwrap();
        assert_eq!(addresses, vec!["1.1.1.1:8443".parse::<SocketAddr>().unwrap()]);
        assert_eq!(url.port(), Some(8443));
        assert_eq!(
            resolve_download_url("file:///etc/passwd", "https://api.registry.example", LOCKED_SNAPSHOT).unwrap_err(),
            "locked Registry snapshot URL has no host"
        );
        assert_eq!(
            resolve_download_url("https://127.0.0.1/s", "https://api.registry.example", LOCKED_SNAPSHOT).unwrap_err(),
            "locked Registry snapshot URL must not target loopback or private network addresses"
        );
    }

    #[test]
    fn transport_pins_dns_keeps_host_and_ignores_proxies() {
        use std::io::{Read, Write};
        if let Ok(endpoint) = std::env::var("CELLSCRIPT_DOWNLOAD_TRANSPORT_TEST") {
            let url = reqwest::Url::parse(&endpoint).unwrap();
            let address = std::env::var("CELLSCRIPT_DOWNLOAD_TRANSPORT_ADDRESS").unwrap().parse().unwrap();
            let response = download_client(&url, &[address], LOCKED_SNAPSHOT).unwrap().get(url).send().unwrap();
            assert_eq!(response.status(), reqwest::StatusCode::FOUND);
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(err) => panic!("local transport peer: {err}"),
                }
            };
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0 && request.len() < 8192);
                request.extend_from_slice(&buffer[..count]);
            }
            let request = String::from_utf8(request).unwrap().to_lowercase();
            assert!(request.starts_with("get /snapshot?signature=123 http/1.1\r\n"));
            assert!(request.contains(&format!("host: download.invalid:{}\r\n", address.port())));
            stream
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        });
        // Only the child process receives these proxy variables. No global
        // environment mutation can race unrelated tests. The DNS name has no
        // system resolution; this tests the transport with a local peer.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli::download_admission::tests::transport_pins_dns_keeps_host_and_ignores_proxies"])
            .env("CELLSCRIPT_DOWNLOAD_TRANSPORT_TEST", format!("http://download.invalid:{}/snapshot?signature=123", address.port()))
            .env("CELLSCRIPT_DOWNLOAD_TRANSPORT_ADDRESS", address.to_string())
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env("ALL_PROXY", "http://127.0.0.1:1")
            .env("http_proxy", "http://127.0.0.1:1")
            .env("all_proxy", "http://127.0.0.1:1")
            .env("NO_PROXY", "")
            .env("no_proxy", "")
            .output()
            .unwrap();
        peer.join().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    }
}
