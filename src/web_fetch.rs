//! Fetches HTML for References metadata on an application background worker.
//! The deadline bounds the caller's wait; an OS DNS lookup cannot be cancelled
//! and can outlive it, so the number of outstanding lookups is capped. Address
//! checks cannot tell whether a VPN or custom route sends public IPs internally.

use encoding_rs::{Encoding, UTF_8};
use std::io::{BufRead, BufReader, Read};
use std::net::{IpAddr, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use url::{Host, Url};

const MAX_URL_BYTES: usize = 8 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 4;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(15);
const DNS_TIMEOUT: Duration = Duration::from_secs(3);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const TIMEOUT: &str = "The web page lookup timed out.";
const BAD_URL: &str = "Enter a complete HTTP or HTTPS link.";
const BAD_HOST: &str = "Only public web addresses are allowed.";
const BAD_HEADERS: &str = "The server returned invalid, incomplete, or oversized HTTP headers.";
const BIG_PAGE: &str = "The HTML page is too large.";

pub(crate) struct Page {
    pub(crate) url: Url,
    pub(crate) html: String,
}

pub(crate) fn public_url(input: &str) -> Result<Url, String> {
    let input = url_text(input)?;
    let (scheme, rest) = input.split_once("://").ok_or(BAD_URL)?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")) {
        return Err(BAD_URL.into());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err(BAD_URL.into());
    }
    // The URL parser normalizes away empty userinfo. Check the original
    // authority so even `https://@host/` is rejected, without changing queries.
    let mut url = Url::parse(input).map_err(|_| BAD_URL)?;
    if authority.contains('@') || !url.username().is_empty() || url.password().is_some() {
        return Err("Links must not contain a username or password.".into());
    }
    // url normalizes an explicitly specified default port away.
    if url.port().is_some() {
        return Err("Only the default HTTP and HTTPS ports are allowed.".into());
    }
    match url.host().ok_or(BAD_URL)? {
        Host::Domain(host) => {
            let name = host.strip_suffix('.').unwrap_or(host);
            if !public_name(name) {
                return Err(BAD_HOST.into());
            }
            // Make curl's hostname and its --resolve key identical. DNS still
            // looks up the absolute name (with a final dot) below.
            if name != host {
                let name = name.to_owned();
                url.set_host(Some(&name)).map_err(|_| BAD_URL)?;
            }
        }
        Host::Ipv4(ip) if public_ip(ip.into()) => {}
        Host::Ipv6(ip) if public_ip(ip.into()) => {}
        _ => return Err(BAD_HOST.into()),
    }
    url.set_fragment(None);
    // Percent/IDNA encoding can grow the original input.
    if url.as_str().len() > MAX_URL_BYTES {
        return Err("The link is too long.".into());
    }
    Ok(url)
}

fn url_text(input: &str) -> Result<&str, String> {
    if input.len() > MAX_URL_BYTES {
        return Err("The link is too long.".into());
    }
    let input = input.trim();
    if input.is_empty() || input.chars().any(|ch| ch.is_control() || ch == '\\') {
        return Err(BAD_URL.into());
    }
    Ok(input)
}

fn public_name(name: &str) -> bool {
    name.len() <= 253
        && name.rsplit_once('.').is_some_and(|(_, suffix)| {
            !matches!(
                suffix,
                "localhost"
                    | "local"
                    | "localdomain"
                    | "internal"
                    | "intranet"
                    | "lan"
                    | "home"
                    | "corp"
                    | "test"
                    | "example"
                    | "invalid"
                    | "onion"
                    | "alt"
                    | "arpa"
            )
        })
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            // Special-purpose, multicast and reserved ranges. Exclude entire
            // IANA assignments even when a few addresses are globally routed.
            const SPECIAL: &[(u32, u32)] = &[
                (0x0000_0000, 8),  // This network
                (0x0a00_0000, 8),  // Private use
                (0x6440_0000, 10), // Shared address space
                (0x7f00_0000, 8),  // Loopback
                (0xa83f_8110, 32), // Azure virtual platform service (168.63.129.16)
                (0xa9fe_0000, 16), // Link-local
                (0xac10_0000, 12), // Private use
                (0xc000_0000, 24), // IETF protocol assignments
                (0xc000_0200, 24), // Documentation
                (0xc01f_c400, 24), // AS112
                (0xc034_c100, 24), // AMT
                (0xc058_6300, 24), // 6to4 relay anycast
                (0xc0a8_0000, 16), // Private use
                (0xc0af_3000, 24), // AS112
                (0xc612_0000, 15), // Benchmarking
                (0xc633_6400, 24), // Documentation
                (0xcb00_7100, 24), // Documentation
                (0xe000_0000, 3),  // Multicast, reserved and limited broadcast
            ];
            let ip = u32::from(ip);
            !SPECIAL.iter().any(|&(network, bits)| {
                let mask = u32::MAX << (32 - bits);
                ip & mask == network
            })
        }
        IpAddr::V6(ip) => {
            // Only 2000::/3 global unicast; this excludes IPv4-mapped, standard
            // NAT64 prefixes, ULA, loopback, link-local and multicast.
            let [a, b, c, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b, c),
                    (0x2001, 0..=0x01ff | 0x0db8, _) // Protocol assignments and documentation
                        | (0x2002, _, _)                // 6to4
                        | (0x2620, 0x004f, 0x8000)     // AS112 service
                        | (0x3fff, 0..=0x0fff, _) // Documentation
                )
        }
    }
}

pub(crate) fn get_page(url: Url) -> Result<Page, String> {
    let deadline = Instant::now() + LOOKUP_TIMEOUT;
    let mut url = public_url(url.as_str())?;
    for hop in 0..=MAX_REDIRECTS {
        match fetch_once(&url, deadline)? {
            Response::Html(html) => return Ok(Page { url, html }),
            Response::Redirect(location) => {
                if hop == MAX_REDIRECTS {
                    return Err("The page redirected too many times.".into());
                }
                url = redirect_url(&url, &location)?;
            }
        }
    }
    unreachable!("the last redirect returns an error")
}

fn redirect_url(base: &Url, location: &str) -> Result<Url, String> {
    let location = url_text(location)?;
    // Inspect the raw authority of network-path and absolute locations before
    // joining, for the same empty-userinfo check as a pasted link.
    if location.starts_with("//") {
        public_url(&format!("{}:{location}", base.scheme()))
    } else if location
        .split(['/', '?', '#'])
        .next()
        .is_some_and(|first| first.contains(':'))
    {
        public_url(location)
    } else {
        let url = base
            .join(location)
            .map_err(|_| "Invalid HTTP redirect link.")?;
        public_url(url.as_str())
    }
}

fn remaining(deadline: Instant) -> Result<Duration, String> {
    let time = deadline.saturating_duration_since(Instant::now());
    // curl interprets a zero timeout as no limit; never round down to zero.
    if time < Duration::from_millis(1) {
        Err(TIMEOUT.into())
    } else {
        Ok(time)
    }
}

fn resolve_public(host: &str, port: u16, deadline: Instant) -> Result<IpAddr, String> {
    const MAX_DNS_WORKERS: usize = 4;
    static DNS_WORKERS: AtomicUsize = AtomicUsize::new(0);
    struct DnsSlot;
    impl Drop for DnsSlot {
        fn drop(&mut self) {
            DNS_WORKERS.fetch_sub(1, Ordering::Relaxed);
        }
    }

    remaining(deadline)?;
    DNS_WORKERS
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
            (count < MAX_DNS_WORKERS).then_some(count + 1)
        })
        .map_err(|_| "Too many web address lookups are still in progress. Try again shortly.")?;
    let slot = DnsSlot;
    let name = format!("{host}.");
    let (send, receive) = mpsc::channel();
    thread::Builder::new()
        .name("web-page-dns".into())
        .spawn(move || {
            let _slot = slot;
            let answer = (name.as_str(), port)
                .to_socket_addrs()
                .map_err(|_| "Could not resolve the web address.")
                .and_then(|addresses| vetted_address(addresses.map(|addr| addr.ip())));
            let _ = send.send(answer);
        })
        .map_err(|error| format!("Could not start web address lookup: {error}"))?;
    receive
        .recv_timeout(remaining(deadline)?.min(DNS_TIMEOUT))
        .map_err(|_| "The web address lookup timed out.")?
        .map_err(str::to_owned)
}

fn vetted_address(addresses: impl IntoIterator<Item = IpAddr>) -> Result<IpAddr, &'static str> {
    let mut first = None;
    for ip in addresses {
        if !public_ip(ip) {
            return Err(BAD_HOST);
        }
        first.get_or_insert(ip);
    }
    // Use one vetted address rather than letting curl do a second lookup.
    first.ok_or("The web address did not resolve to an IP address.")
}

fn fetch_once(url: &Url, deadline: Instant) -> Result<Response, String> {
    let port = url.port_or_known_default().ok_or(BAD_URL)?;
    let mut curl = Command::new("/usr/bin/curl");
    curl.args([
        "--disable", // Must come first to ignore .curlrc.
        "--proto",
        "=http,https",
        "--globoff",
        "--proxy",
        "",
        "--noproxy",
        "*",
        "--max-redirs",
        "0",
        "--disallow-username-in-url",
        "--silent",
        "--no-buffer",
        "--include",
        "--user-agent",
        "Lustrine",
        "--header",
        "Accept: text/html, application/xhtml+xml",
        "--header",
        "Accept-Encoding: identity",
        "--max-filesize",
    ])
    .arg(MAX_HTML_BYTES.to_string());
    // An IP literal has already been checked and curl uses it without DNS.
    if let Some(Host::Domain(host)) = url.host() {
        let address = match resolve_public(host, port, deadline)? {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        };
        curl.arg("--resolve")
            .arg(format!("{host}:{port}:{address}"));
    }
    let time = remaining(deadline)?;
    let timeout_arg = |time: Duration| format!("{:.3}", time.as_secs_f64());
    let mut child = curl
        .arg("--connect-timeout")
        .arg(timeout_arg(time.min(CONNECT_TIMEOUT)))
        .arg("--max-time")
        .arg(timeout_arg(time))
        .arg("--url")
        .arg(url.as_str())
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Could not start /usr/bin/curl for web lookup: {error}"))?;

    let response = read_response(&mut BufReader::new(
        child.stdout.take().expect("curl stdout was piped"),
    ));
    if !matches!(response, Ok(Response::Html(_))) {
        // No need to download a redirect/non-HTML body, or keep reading over the cap.
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| format!("Could not wait for web lookup: {error}"))?;
    match (response, status.code()) {
        (redirect @ Ok(Response::Redirect(_)), _) => redirect,
        (_, Some(28)) => Err(TIMEOUT.into()),
        (_, Some(63)) => Err(BIG_PAGE.into()),
        (_, Some(5..=7)) => Err("Could not connect to the web address.".into()),
        (_, Some(35 | 51 | 60)) => Err("Could not connect securely to the web address.".into()),
        (Ok(Response::Html(_)), _) if !status.success() => {
            Err("The HTML download did not complete.".into())
        }
        (response, _) => response,
    }
}

#[derive(Debug)]
enum Response {
    Redirect(String),
    Html(String),
}

struct Headers {
    status: u16,
    location: Option<String>,
    content_type: Option<String>,
    content_encoding: Option<String>,
}

fn read_response(reader: &mut impl BufRead) -> Result<Response, String> {
    let headers = read_headers(reader)?;
    match headers.status {
        301 | 302 | 303 | 307 | 308 => {
            return headers
                .location
                .filter(|s| !s.is_empty())
                .map(Response::Redirect)
                .ok_or_else(|| "The server redirected without a Location header.".into());
        }
        200..=299 if !matches!(headers.status, 204..=206) => {}
        status => {
            return Err(format!(
                "The server did not return a web page (HTTP {status})."
            ));
        }
    }
    let encoding = html_encoding(headers.content_type.as_deref())?;
    if headers
        .content_encoding
        .as_deref()
        .is_some_and(|encoding| !encoding.eq_ignore_ascii_case("identity"))
    {
        return Err("The server sent an unsupported HTTP content encoding.".into());
    }
    // Older curl versions only cap transfers with known lengths. Keep a hard
    // cap on bytes read even for chunked and close-delimited responses.
    let mut body = Vec::new();
    reader
        .take((MAX_HTML_BYTES + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|error| format!("Could not read the HTML page: {error}"))?;
    if body.len() > MAX_HTML_BYTES {
        return Err(BIG_PAGE.into());
    }
    let (html, _, malformed) = encoding.decode(&body);
    if malformed {
        return Err("The HTML did not match its declared character encoding.".into());
    }
    Ok(Response::Html(html.into_owned()))
}

fn read_headers(reader: &mut impl BufRead) -> Result<Headers, &'static str> {
    let mut reader = reader.take(MAX_HEADER_BYTES as u64);
    let mut line = Vec::new();
    loop {
        let status_line = header_line(&mut reader, &mut line)?;
        let mut parts = status_line.splitn(3, |&b| b == b' ');
        if !matches!(
            parts.next(),
            Some(b"HTTP/1.0" | b"HTTP/1.1" | b"HTTP/2" | b"HTTP/3")
        ) {
            return Err(BAD_HEADERS);
        }
        let code = parts.next().ok_or(BAD_HEADERS)?;
        if code.len() != 3 || !code.iter().all(u8::is_ascii_digit) {
            return Err(BAD_HEADERS);
        }
        let status = u16::from(code[0] - b'0') * 100
            + u16::from(code[1] - b'0') * 10
            + u16::from(code[2] - b'0');
        if !(100..=599).contains(&status) || status == 101 {
            return Err(BAD_HEADERS);
        }
        let mut headers = Headers {
            status,
            location: None,
            content_type: None,
            content_encoding: None,
        };
        loop {
            let line = header_line(&mut reader, &mut line)?;
            if line.is_empty() {
                break;
            }
            let colon = line.iter().position(|&b| b == b':').ok_or(BAD_HEADERS)?;
            let (name, value) = (&line[..colon], &line[colon + 1..]);
            if name.is_empty()
                || !name.iter().copied().all(token_byte)
                || value.iter().any(|&b| b.is_ascii_control() && b != b'\t')
            {
                return Err(BAD_HEADERS);
            }
            let field = if name.eq_ignore_ascii_case(b"location") {
                &mut headers.location
            } else if name.eq_ignore_ascii_case(b"content-type") {
                &mut headers.content_type
            } else if name.eq_ignore_ascii_case(b"content-encoding") {
                &mut headers.content_encoding
            } else {
                continue;
            };
            if field.is_some() {
                return Err(BAD_HEADERS);
            }
            *field = Some(
                std::str::from_utf8(value)
                    .map_err(|_| BAD_HEADERS)?
                    .trim_matches([' ', '\t'])
                    .to_owned(),
            );
        }
        // 100 Continue, 103 Early Hints, etc. aren't the response to use.
        if status >= 200 {
            return Ok(headers);
        }
    }
}

fn header_line<'a>(
    reader: &mut impl BufRead,
    line: &'a mut Vec<u8>,
) -> Result<&'a [u8], &'static str> {
    line.clear();
    reader.read_until(b'\n', line).map_err(|_| BAD_HEADERS)?;
    let line = line.strip_suffix(b"\n").ok_or(BAD_HEADERS)?;
    Ok(line.strip_suffix(b"\r").unwrap_or(line))
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn html_encoding(value: Option<&str>) -> Result<&'static Encoding, &'static str> {
    const NOT_HTML: &str = "The server did not return an HTML page.";
    const CHARSET: &str = "The server declared an unsupported HTML character encoding.";
    let mut fields = value.ok_or(NOT_HTML)?.split(';');
    let media_type = fields.next().unwrap_or_default().trim();
    if !(media_type.eq_ignore_ascii_case("text/html")
        || media_type.eq_ignore_ascii_case("application/xhtml+xml"))
    {
        return Err(NOT_HTML);
    }
    let mut encoding = None;
    for parameter in fields {
        let (name, value) = parameter.split_once('=').ok_or(BAD_HEADERS)?;
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || !name.bytes().all(token_byte) {
            return Err(BAD_HEADERS);
        }
        // Accept tokens and simple quoted values; don't try to interpret
        // quoted semicolons or escapes as separate media-type parameters.
        let value = if let Some(value) = value.strip_prefix('"') {
            let value = value.strip_suffix('"').ok_or(BAD_HEADERS)?;
            if value.contains(['"', '\\']) {
                return Err(BAD_HEADERS);
            }
            value
        } else if !value.is_empty() && value.bytes().all(token_byte) {
            value
        } else {
            return Err(BAD_HEADERS);
        };
        if name.eq_ignore_ascii_case("charset") {
            if encoding.is_some() {
                return Err(BAD_HEADERS);
            }
            encoding = Some(Encoding::for_label_no_replacement(value.as_bytes()).ok_or(CHARSET)?);
        }
    }
    Ok(encoding.unwrap_or(UTF_8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn normalizes_public_urls_without_dropping_queries() {
        let url = public_url(" HTTPS://Example.COM.:443/a?q=user@example.com&other=%2F#section\n")
            .unwrap();
        assert_eq!(
            url.as_str(),
            "https://example.com/a?q=user@example.com&other=%2F"
        );
        assert!(public_url("http://8.8.8.8:80/").is_ok());
        assert!(public_url("https://[2606:4700:4700::1111]/").is_ok());
        assert!(public_url("https://bücher.de/").is_ok());
    }

    #[test]
    fn rejects_non_public_or_ambiguous_urls() {
        for input in [
            "",
            "example.com",
            "file:///etc/hosts",
            "https:///example.com",
            "https://example.com:80/",
            "http://example.com:443/",
            "http://example.com:8080/",
            "https://user:pass@example.com/",
            "https://@example.com/",
            "https://user%40email@example.com/",
            "http://localhost/",
            "http://sub.localhost./",
            "http://intranet/",
            "http://host.local/",
            "http://router.home.arpa/",
            "http://name.internal/",
            "http://example..com/",
            "http://example.com\\path",
            "http://exam\nple.com/",
            "http://%6cocalhost/",
            "http://127.1/",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://169.254.169.254/",
            "http://[::1]/",
            "http://[::ffff:8.8.8.8]/",
        ] {
            assert!(public_url(input).is_err(), "accepted {input:?}");
        }
        assert!(
            public_url(&format!(
                "https://example.com/?q={}",
                "a".repeat(MAX_URL_BYTES)
            ))
            .is_err()
        );
        assert!(
            public_url(&format!(
                "https://example.com/{}",
                "é".repeat(MAX_URL_BYTES / 4)
            ))
            .is_err()
        );
    }

    #[test]
    fn fetch_rejects_an_unvalidated_url_before_curl() {
        let local = Url::parse("http://127.0.0.1/").unwrap();
        assert!(matches!(get_page(local), Err(error) if error == BAD_HOST));
    }

    #[test]
    fn revalidates_redirect_links_before_fetching() {
        let base = public_url("https://example.com/a/b?old").unwrap();
        let next = redirect_url(&base, "../paper?id=2#abstract").unwrap();
        assert_eq!(next.as_str(), "https://example.com/paper?id=2");
        assert_eq!(
            redirect_url(&base, "//example.org/?q=@").unwrap().as_str(),
            "https://example.org/?q=@"
        );
        for bad in [
            "//127.1/",
            "//@example.org/",
            "https://@example.org/",
            "https:example.org",
            "//host.local/",
            "file:///tmp/file",
            "\\\\example.org",
            "https://example.org:8080/",
        ] {
            assert!(redirect_url(&base, bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn rejects_special_ips_and_mixed_dns_answers() {
        for text in [
            "0.1.2.3",
            "10.20.30.40",
            "100.64.0.0",
            "100.127.255.255",
            "127.255.255.255",
            "168.63.129.16",
            "169.254.1.1",
            "172.31.255.255",
            "192.0.0.9",
            "192.0.2.1",
            "192.31.196.1",
            "192.52.193.1",
            "192.88.99.1",
            "192.168.10.1",
            "192.175.48.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "100::1",
            "2001::1",
            "2001:1ff::1",
            "2001:db8::1",
            "2002:0808:0808::1",
            "2620:4f:8000::1",
            "3fff:fff::1",
            "fc00::1",
            "fd00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!public_ip(text.parse().unwrap()), "accepted {text}");
        }
        let public: Vec<IpAddr> = [
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.0",
            "172.32.0.0",
            "2001:4860::8888",
            "2606:4700::1111",
        ]
        .into_iter()
        .map(|text| text.parse().unwrap())
        .collect();
        assert_eq!(vetted_address(public.iter().copied()), Ok(public[0]));
        assert!(vetted_address([public[0], "::1".parse().unwrap()]).is_err());
        assert!(vetted_address([]).is_err());
    }

    #[test]
    fn parses_final_status_and_headers_without_treating_body_as_headers() {
        let response = b"HTTP/1.1 103 Early Hints\r\nLink: </style.css>; rel=preload\r\n\r\nHTTP/2 200\r\ncOnTeNt-TyPe:\tText/HTML; Charset=\"UTF-8\"\r\nSet-Cookie: ignored=1\r\n\r\nHTTP/1.1 302 Found\r\nLocation: /wrong\r\n\r\n";
        assert!(
            matches!(read_response(&mut Cursor::new(response)).unwrap(), Response::Html(html) if html.starts_with("HTTP/1.1 302"))
        );
        let redirect = b"HTTP/1.1 308 Permanent Redirect\r\nlOcAtIoN: /real?q=2\t\r\n\r\nhtml body";
        let mut reader = Cursor::new(redirect);
        assert!(
            matches!(read_response(&mut reader).unwrap(), Response::Redirect(location) if location == "/real?q=2")
        );
        assert_eq!(reader.fill_buf().unwrap(), b"html body");
    }

    #[test]
    fn decodes_a_legacy_html_charset_from_the_response_header() {
        let response = b"HTTP/2 200\r\nContent-Type: text/html; charset=iso-8859-1\r\n\r\n<title>caf\xe9</title>";
        assert!(
            matches!(read_response(&mut Cursor::new(response)).unwrap(), Response::Html(html) if html == "<title>café</title>")
        );
    }

    #[test]
    fn rejects_bad_headers_unsuitable_responses_and_streamed_overflow() {
        for response in [
            &b"HTTP/2 302\r\n\r\n"[..],
            b"HTTP/2 301\r\nLocation: /one\r\nLocation: /two\r\n\r\n",
            b"HTTP/1.1 200 OK\r\n Content-Type: text/html\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n",
            b"HTTP/2 404\r\nContent-Type: text/html\r\n\r\n404 page",
            b"HTTP/2 200\r\nContent-Type: application/pdf\r\n\r\npdf",
            b"HTTP/2 200\r\nContent-Type: text/html; charset=not-an-encoding\r\n\r\nhtml",
            b"HTTP/2 200\r\nContent-Type: text/html\r\nContent-Encoding: gzip\r\n\r\nhtml",
            b"HTTP/2 200\r\nContent-Type: text/html\r\n\r\n\xff",
        ] {
            assert!(
                read_response(&mut Cursor::new(response)).is_err(),
                "accepted {response:?}"
            );
        }
        let start = &b"HTTP/2 200\r\nContent-Type: text/html\r\n"[..];
        let mut huge_header = start.chain(&b"X-Long: "[..]).chain(std::io::repeat(b'x'));
        assert_eq!(
            read_response(&mut BufReader::new(&mut huge_header)).unwrap_err(),
            BAD_HEADERS
        );
        let mut huge_body = start.chain(&b"\r\n"[..]).chain(std::io::repeat(b'x'));
        assert_eq!(
            read_response(&mut BufReader::new(&mut huge_body)).unwrap_err(),
            BIG_PAGE
        );
    }
}
