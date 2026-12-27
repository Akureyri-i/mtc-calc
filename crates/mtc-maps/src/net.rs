//! HTTP for the map data.
//!
//! Requests go through the HTTP proxy Windows is set to for the user (a VPN client's "system
//! proxy" mode sets it; the HTTP library reads none on its own) and directly when connecting
//! through it fails. One download of a file runs at a time: another asking for the same file
//! waits for it instead of writing the same partial file. Downloads for the map on screen are
//! urgent: background ones (the other maps' pictures) start no new file or block while one runs.
//! What the downloads did this run is summed up for the log and the statistics record, and how far
//! the running ones are is there for the notification area icon.

use std::cell::Cell;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A read waiting longer gives the connection up.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// A read waiting this long counts as a stall in the summary (the connection carried on).
pub(crate) const STALL: Duration = Duration::from_secs(5);

/// What a download is for; the summary counts them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Heightmap,
    Terrain,
    /// The profile panel's layers beside the terrain layer: bare ground, kinds, water.
    Profile,
    /// A map's ground, water and obstacles (`WORLD_FILE`).
    World,
}

const KINDS: usize = 5;

/// What the map data downloads did this run. Counts by kind are in `Kind` order (picture,
/// heightmap, terrain layer, profile layers, ground and obstacles).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct DownloadSummary {
    /// Files the cache lacked when they were needed: the pictures at start, the heightmap and
    /// terrain layer of each map played.
    pub missing: [u32; KINDS],
    /// Files that arrived, and downloads of a file that failed.
    pub arrived: [u32; KINDS],
    pub failed: [u32; KINDS],
    /// Failed connections: not connected (no TCP or TLS connection), stalled past the read
    /// timeout, anything else (cut short, an HTTP error, not a PNG).
    pub not_connected: u32,
    pub stalled: u32,
    pub other: u32,
    /// Reads that waited `STALL` or longer and went on, and of them those that waited under 10 s,
    /// 10–20 s and 20 s up to `READ_TIMEOUT`.
    pub stalls: u32,
    pub stall_waits: [u32; 3],
    /// Bytes of downloads that failed part way (fetched again from the start: the map service
    /// sends whole files only, a byte range is answered with all of it; from the data host a block).
    pub lost_bytes: u64,
    /// Blocks of the data host's files: arrived this run, asked for again (a connection that broke
    /// or hung, or a block that came damaged), and found in the cache from a download an earlier
    /// run left unfinished.
    pub blocks: u32,
    pub blocks_again: u32,
    pub blocks_kept: u32,
    /// Bytes of the files that arrived whole, and the seconds they took.
    pub bytes: u64,
    pub seconds: f64,
    /// Requests sent through the Windows proxy, and ones sent directly after it failed.
    pub via_proxy: u32,
    pub proxy_failed: u32,
}

static SUMMARY: Mutex<DownloadSummary> = Mutex::new(DownloadSummary {
    missing: [0; KINDS],
    arrived: [0; KINDS],
    failed: [0; KINDS],
    not_connected: 0,
    stalled: 0,
    other: 0,
    stalls: 0,
    stall_waits: [0; 3],
    lost_bytes: 0,
    blocks: 0,
    blocks_again: 0,
    blocks_kept: 0,
    bytes: 0,
    seconds: 0.0,
    via_proxy: 0,
    proxy_failed: 0,
});

fn summary() -> MutexGuard<'static, DownloadSummary> {
    SUMMARY.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What the map data downloads did so far this run.
pub fn download_summary() -> DownloadSummary {
    summary().clone()
}

thread_local! {
    static THREAD_STALLS: Cell<u32> = const { Cell::new(0) };
}

/// Read stalls seen on the calling thread so far: lets a sequential background downloader detect
/// stalls on its own transfer without being affected by concurrent transfers on other threads.
pub fn thread_stalls() -> u32 {
    THREAD_STALLS.with(Cell::get)
}

/// `count` files of `kind` the cache lacks now that they are needed.
pub fn note_missing(kind: Kind, count: u32) {
    summary().missing[kind as usize] += count;
}

/// A file of `kind` arrived, or its download failed.
pub(crate) fn note_file(kind: Kind, arrived: bool) {
    let mut s = summary();
    if arrived {
        s.arrived[kind as usize] += 1;
    } else {
        s.failed[kind as usize] += 1;
    }
}

/// Counts blocks of the data host's files (`DownloadSummary::blocks` and the two after it).
pub(crate) fn note_blocks(arrived: u32, again: u32, kept: u32) {
    let mut s = summary();
    s.blocks += arrived;
    s.blocks_again += again;
    s.blocks_kept += kept;
}

/// How far the downloads running now are, all together since none last ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub bytes: u64,
    /// Of the files begun: one waiting for its turn is not in it yet.
    pub of: u64,
}

struct Transfers {
    running: u32,
    sum: Progress,
}

static TRANSFERS: Mutex<Transfers> = Mutex::new(Transfers { running: 0, sum: Progress { bytes: 0, of: 0 } });

fn transfers() -> MutexGuard<'static, Transfers> {
    TRANSFERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How far the running downloads are; `None` while none runs.
pub fn progress() -> Option<Progress> {
    let t = transfers();
    (t.running > 0 && t.sum.of > 0).then_some(t.sum)
}

/// One file's part in `progress`: what it brought stays in the sum once it is whole, and leaves it
/// when it is dropped unfinished.
pub(crate) struct Transfer {
    own: Progress,
}

impl Transfer {
    pub(crate) fn start(of: u64) -> Self {
        let mut t = transfers();
        t.running += 1;
        t.sum.of += of;
        Self { own: Progress { bytes: 0, of } }
    }

    pub(crate) fn add(&mut self, bytes: u64) {
        self.own.bytes += bytes;
        transfers().sum.bytes += bytes;
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        let mut t = transfers();
        if self.own.bytes < self.own.of {
            t.sum.bytes -= self.own.bytes;
            t.sum.of -= self.own.of;
        }
        t.running -= 1;
        if t.running == 0 {
            t.sum = Progress::default();
        }
    }
}

/// Why a request gave no file.
#[derive(Debug)]
pub(crate) enum Failure {
    NotConnected(String),
    Stalled(String),
    /// The server has no such file.
    Absent(String),
    Other(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConnected(e) => write!(f, "not connected: {e}"),
            Self::Stalled(e) => write!(f, "stalled: {e}"),
            Self::Absent(e) | Self::Other(e) => f.write_str(e),
        }
    }
}

impl From<Failure> for io::Error {
    fn from(f: Failure) -> Self {
        io::Error::other(f.to_string())
    }
}

fn timed_out(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
}

fn classify(e: ureq::Error) -> Failure {
    use ureq::ErrorKind as K;
    match e {
        ureq::Error::Status(code @ (404 | 410), _) => Failure::Absent(format!("HTTP {code}")),
        ureq::Error::Status(code, _) => Failure::Other(format!("HTTP {code}")),
        ureq::Error::Transport(t) => match t.kind() {
            K::Dns | K::ConnectionFailed | K::ProxyConnect | K::ProxyUnauthorized => Failure::NotConnected(t.to_string()),
            K::Io if std::error::Error::source(&t).and_then(|s| s.downcast_ref::<io::Error>()).is_some_and(timed_out) => Failure::Stalled(t.to_string()),
            _ => Failure::Other(t.to_string()),
        },
    }
}

/// An agent keeping up to `kept` connections open between requests.
fn agent(proxy: Option<ureq::Proxy>, kept: usize) -> ureq::Agent {
    let builder = ureq::AgentBuilder::new().timeout_connect(CONNECT_TIMEOUT).timeout_read(READ_TIMEOUT).max_idle_connections_per_host(kept);
    match proxy {
        Some(p) => builder.proxy(p).build(),
        None => builder.build(),
    }
}

/// The route last logged: the proxy in use (`Some`) or none.
static ROUTE: Mutex<Option<Option<String>>> = Mutex::new(None);

fn log_route(proxy: Option<&str>, note: &str) {
    let mut last = ROUTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let now = proxy.map(str::to_owned);
    if last.as_ref() != Some(&now) {
        match proxy {
            Some(p) => log::info!("Map data downloads go through the Windows proxy {}{note}", without_credentials(p)),
            None => log::info!("Map data downloads connect directly{note}"),
        }
        *last = Some(now);
    }
}

/// The proxy as the log shows it: without a user name and password written into it.
fn without_credentials(proxy: &str) -> String {
    let (scheme, rest) = proxy.split_once("://").map_or(("", proxy), |(s, r)| (s, r));
    let host = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
    if scheme.is_empty() { host.to_owned() } else { format!("{scheme}://{host}") }
}

fn is_loopback(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or(url);
    if rest.starts_with("[::1]") {
        return true;
    }
    let host = rest.split(['/', ':']).next().unwrap_or("");
    host == "localhost" || host.starts_with("127.")
}

/// Where requests go: through the Windows proxy when one is set, directly once connecting through
/// it failed. Connections are kept open between requests, so the blocks of a file share them.
pub(crate) struct Connections {
    proxy: Option<(String, ureq::Agent)>,
    proxy_down: AtomicBool,
    direct: ureq::Agent,
}

impl Connections {
    /// For requests to `url`'s server, up to `kept` at once; 0: a connection of its own for each.
    pub(crate) fn to(url: &str, kept: usize) -> Self {
        Self::through(system_proxy().filter(|_| !is_loopback(url)), kept)
    }

    fn through(proxy: Option<String>, kept: usize) -> Self {
        let proxy = proxy.and_then(|p| ureq::Proxy::new(&p).ok().map(|parsed| (p, agent(Some(parsed), kept))));
        Self { proxy, proxy_down: AtomicBool::new(false), direct: agent(None, kept) }
    }

    fn call(&self, url: &str) -> Result<ureq::Response, Failure> {
        use ureq::ErrorKind as K;
        match &self.proxy {
            Some((proxy, agent)) if !self.proxy_down.load(Ordering::Relaxed) => match agent.get(url).call() {
                Ok(response) => {
                    summary().via_proxy += 1;
                    log_route(Some(proxy), "");
                    return Ok(response);
                }
                Err(ureq::Error::Transport(t)) if matches!(t.kind(), K::ConnectionFailed | K::ProxyConnect | K::ProxyUnauthorized | K::InvalidProxyUrl | K::Dns) => {
                    self.proxy_down.store(true, Ordering::Relaxed);
                    summary().proxy_failed += 1;
                    log_route(None, &format!(" (the Windows proxy {} failed: {t})", without_credentials(proxy)));
                }
                Err(e) => return Err(classify(e)),
            },
            Some(_) => {}
            None => log_route(None, ""),
        }
        self.direct.get(url).call().map_err(classify)
    }

    /// The whole body of `url`, at most `limit` bytes; one shorter than its Content-Length fails.
    /// Counts its stalls and failure, and the bytes and time of a body that arrived whole. `heard`
    /// is called whenever something of it arrives, with the bytes here so far.
    pub(crate) fn fetch(&self, url: &str, limit: u64, heard: &dyn Fn(usize)) -> Result<Vec<u8>, Failure> {
        self.fetch_shown(url, limit, heard, false)
    }

    /// As `fetch`, with the body in `progress` when `shown`.
    fn fetch_shown(&self, url: &str, limit: u64, heard: &dyn Fn(usize), shown: bool) -> Result<Vec<u8>, Failure> {
        let started = Instant::now();
        let result = self.call(url).and_then(|r| read_body(r, limit, heard, shown));
        let mut s = summary();
        match &result {
            Ok(bytes) => {
                s.bytes += bytes.len() as u64;
                s.seconds += started.elapsed().as_secs_f64();
            }
            Err(Failure::NotConnected(_)) => s.not_connected += 1,
            Err(Failure::Stalled(_)) => s.stalled += 1,
            Err(Failure::Absent(_) | Failure::Other(_)) => s.other += 1,
        }
        result
    }
}

/// The whole body of `url` over a connection of its own (`Connections::fetch`), shown in `progress`.
pub(crate) fn fetch(url: &str, limit: u64) -> Result<Vec<u8>, Failure> {
    Connections::to(url, 1).fetch_shown(url, limit, &|_| {}, true)
}

fn read_body(response: ureq::Response, limit: u64, heard: &dyn Fn(usize), shown: bool) -> Result<Vec<u8>, Failure> {
    let expected: Option<usize> = response.header("Content-Length").and_then(|v| v.parse().ok());
    let mut reader = response.into_reader().take(limit);
    let mut bytes = Vec::with_capacity(expected.unwrap_or(0).min(limit as usize));
    let mut transfer = expected.filter(|_| shown).map(|n| Transfer::start(n as u64));
    let mut chunk = vec![0u8; 64 << 10];
    loop {
        let waited = Instant::now();
        let read = reader.read(&mut chunk);
        let wait = waited.elapsed();
        let n = match read {
            Ok(n) => n,
            Err(e) => {
                summary().lost_bytes += bytes.len() as u64;
                return Err(if timed_out(&e) { Failure::Stalled(e.to_string()) } else { Failure::Other(e.to_string()) });
            }
        };
        if wait >= STALL {
            THREAD_STALLS.with(|c| c.set(c.get().saturating_add(1)));
            let mut s = summary();
            s.stalls += 1;
            s.stall_waits[if wait < Duration::from_secs(10) { 0 } else if wait < Duration::from_secs(20) { 1 } else { 2 }] += 1;
        }
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        heard(bytes.len());
        if let Some(t) = &mut transfer {
            t.add(n as u64);
        }
    }
    if let Some(n) = expected
        && n != bytes.len()
    {
        summary().lost_bytes += bytes.len() as u64;
        return Err(Failure::Other(format!("cut short: {} of {n} bytes", bytes.len())));
    }
    Ok(bytes)
}

struct Traffic {
    /// Files being downloaded.
    files: Vec<PathBuf>,
    /// Urgent downloads running.
    urgent: usize,
}

static TRAFFIC: Mutex<Traffic> = Mutex::new(Traffic { files: Vec::new(), urgent: 0 });
static TRAFFIC_CHANGED: Condvar = Condvar::new();

fn traffic() -> MutexGuard<'static, Traffic> {
    TRAFFIC.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A file's download in progress (`claim`); ends when dropped.
pub(crate) struct Claim {
    path: PathBuf,
    urgent: bool,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut t = traffic();
        t.files.retain(|p| p != &self.path);
        if self.urgent {
            t.urgent -= 1;
        }
        TRAFFIC_CHANGED.notify_all();
    }
}

/// Claims the download of `path`. `None`: another download of it was running and has ended (the
/// file is in place when it succeeded). A background claim (`urgent` false) first waits while an
/// urgent download runs.
pub(crate) fn claim(path: &Path, urgent: bool) -> Option<Claim> {
    let mut t = traffic();
    let mut waited_for_it = false;
    loop {
        if t.files.iter().any(|p| p == path) {
            waited_for_it = true;
        } else if waited_for_it {
            return None;
        } else if urgent || t.urgent == 0 {
            break;
        }
        t = TRAFFIC_CHANGED.wait(t).unwrap_or_else(std::sync::PoisonError::into_inner);
    }
    t.files.push(path.to_path_buf());
    if urgent {
        t.urgent += 1;
    }
    Some(Claim { path: path.to_path_buf(), urgent })
}

/// Waits while an urgent download runs: called by a background one between its blocks.
pub(crate) fn give_way() {
    let mut t = traffic();
    while t.urgent > 0 {
        t = TRAFFIC_CHANGED.wait(t).unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

/// The HTTP proxy Windows is set to for the user ("http://127.0.0.1:7890"); `None` when it is off,
/// set to a SOCKS proxy only, or left to a configuration script.
pub fn system_proxy() -> Option<String> {
    let (enabled, server) = internet_settings();
    if !enabled {
        return None;
    }
    proxy_from_setting(&server?)
}

/// The proxy for HTTPS in a Windows proxy setting: "host:port" for every protocol, or
/// "http=host:port;https=host:port;socks=host:port" per protocol (the HTTPS one, else the HTTP
/// one; a SOCKS one alone is not used).
fn proxy_from_setting(setting: &str) -> Option<String> {
    let entries: Vec<(&str, &str)> = setting
        .split(';')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(|e| e.split_once('=').map_or(("", e), |(k, v)| (k.trim(), v.trim())))
        .collect();
    let address = ["https", "http", ""].iter().find_map(|want| entries.iter().find(|(k, _)| k.eq_ignore_ascii_case(want)).map(|e| e.1))?;
    let address = address.strip_prefix("http://").unwrap_or(address).trim_end_matches('/');
    (!address.is_empty() && !address.contains("://")).then(|| format!("http://{address}"))
}

/// Whether the user's Windows proxy is on, and its setting.
#[cfg(windows)]
fn internet_settings() -> (bool, Option<String>) {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::HSTRING;
    let key = HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
    let enable = HSTRING::from("ProxyEnable");
    let server = HSTRING::from("ProxyServer");
    let mut value = 0u32;
    let mut size = 4u32;
    // Safety: the buffers and their sizes are passed together and outlive the calls.
    let enabled = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &enable, RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut size)) } == ERROR_SUCCESS && value != 0;
    let mut size = 0u32;
    if unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &server, RRF_RT_REG_SZ, None, None, Some(&mut size)) } != ERROR_SUCCESS {
        return (enabled, None);
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2).max(1)];
    if unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &server, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size)) } != ERROR_SUCCESS {
        return (enabled, None);
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    (enabled, Some(String::from_utf16_lossy(&buffer[..end])))
}

#[cfg(not(windows))]
fn internet_settings() -> (bool, Option<String>) {
    (false, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_logged_without_credentials() {
        assert_eq!(without_credentials("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(without_credentials("http://user:p@ss@proxy.corp:8080"), "http://proxy.corp:8080");
        assert_eq!(without_credentials("user:pass@proxy:3128"), "proxy:3128");
    }

    #[test]
    fn the_https_proxy_of_a_windows_setting() {
        assert_eq!(proxy_from_setting("127.0.0.1:7890").as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(proxy_from_setting("http://127.0.0.1:10809").as_deref(), Some("http://127.0.0.1:10809"));
        assert_eq!(proxy_from_setting("http=127.0.0.1:8080;https=127.0.0.1:8443;socks=127.0.0.1:1080").as_deref(), Some("http://127.0.0.1:8443"));
        assert_eq!(proxy_from_setting("ftp=10.0.0.1:21; http=10.0.0.1:3128").as_deref(), Some("http://10.0.0.1:3128"));
        assert_eq!(proxy_from_setting("socks=127.0.0.1:1080"), None);
        assert_eq!(proxy_from_setting("socks5://127.0.0.1:1080"), None);
        assert_eq!(proxy_from_setting(""), None);
    }

    /// The user's setting reads as text, whether the proxy is on or not.
    #[test]
    fn the_windows_proxy_setting_reads() {
        let (enabled, server) = internet_settings();
        eprintln!("Windows proxy: on {enabled}, setting {server:?}, used {:?}", system_proxy());
        assert!(server.as_deref().is_none_or(|s| !s.contains('\0')));
    }

    #[test]
    fn local_addresses_skip_the_proxy() {
        assert!(is_loopback("http://127.0.0.1:41234/manifest.json"));
        assert!(is_loopback("http://localhost/x"));
        assert!(!is_loopback("https://data.mtc-calc.dev/maps/v1/x/user.png"));
    }

    /// Answers every request on a local port with `body`.
    fn answering(body: &'static str) -> String {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = io::BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let _ = write!(reader.get_mut(), "HTTP/1.1 200 OK
Content-Length: {}
Connection: close

{body}", body.len());
            }
        });
        address
    }

    /// Through a proxy that answers, the request goes to it; with one that is not running, directly.
    #[test]
    fn through_the_proxy_and_directly_when_it_is_down() {
        let url = format!("http://{}/user.png", answering("direct"));
        let proxy = format!("http://{}", answering("via proxy"));
        let call_through = |url: &str, proxy: Option<String>| Connections::through(proxy, 1).call(url);
        assert_eq!(call_through(&url, Some(proxy)).unwrap().into_string().unwrap(), "via proxy");
        // Nobody listens on port 1, and it is never handed out: a port just let go can be another
        // test's server by the time it is called.
        assert_eq!(call_through(&url, Some("http://127.0.0.1:1".into())).unwrap().into_string().unwrap(), "direct");
        assert_eq!(call_through(&url, None).unwrap().into_string().unwrap(), "direct");
    }

    /// A second download of a file waits for the first and does not run; a background one waits
    /// while an urgent one runs.
    #[test]
    fn one_download_of_a_file_and_urgent_ones_first() {
        let path = std::env::temp_dir().join("mtc-claim-test").join("a.png");
        let first = claim(&path, true).expect("first");
        // The clock starts once both threads run: a busy machine takes its time to start them.
        let (up, both_up) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn({
            let (path, up) = (path.clone(), up.clone());
            move || {
                up.send(()).unwrap();
                claim(&path, false).is_none()
            }
        });
        let other = std::env::temp_dir().join("mtc-claim-test").join("b.png");
        let background = std::thread::spawn(move || {
            up.send(()).unwrap();
            let started = Instant::now();
            drop(claim(&other, false).expect("background"));
            started.elapsed()
        });
        both_up.recv().and_then(|()| both_up.recv()).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        drop(first);
        assert!(waiting.join().unwrap(), "the same file is not downloaded twice");
        assert!(background.join().unwrap() >= Duration::from_millis(100), "the background download waited");
    }
}
