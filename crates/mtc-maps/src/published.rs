//! The map data we publish ourselves: `manifest.json` names, per map, its files with their size and
//! SHA-256, and the blocks each is cut into, named by their own SHA-256 (`blocks/<sha256>`;
//! `tools/data-host/build.py` writes them).
//!
//! A slow line that breaks every megabyte or so never gets a large file through one connection, so a
//! file is fetched block by block over several: each block is checked and put on disk as it arrives
//! (`<cache>/parts`), a connection that breaks costs its own block only, and a download cut short,
//! by the program's end too, goes on with the blocks it lacks. Once all are in, the file is put
//! together, checked as a whole and moved into place.
//!
//! Some networks let a connection to the host carry about 25 KB and then nothing more, however often
//! it is tried: no block comes through. Each block is published a second time in pieces smaller than
//! that (`pieces/<sha256 of the block>/<number>`, `Cut`), fetched one a connection once the
//! connections are seen to end so (`State::capped`).

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::net::{self, Connections, Failure, Kind};
use crate::{hex, sha256_file, sha256_hex};

const SERVICE: &str = "https://data.mtc-calc.dev/world/v1";
/// The last manifest downloaded, in the cache folder: it stands in while the service cannot be
/// reached, so what is here already keeps being used.
const MANIFEST_FILE: &str = "world-manifest.json";
/// Blocks of unfinished downloads, in the cache folder.
const PARTS_DIR: &str = "parts";
/// Blocks fetched at once. A connection stalls on its own while others carry on, so a few of them
/// keep a bad line busy; the blocks are small enough that a line that is only slow finishes each.
const CONNECTIONS: usize = 6;
/// A download is given up (to be tried again later, from the blocks it has) once this many requests
/// in a row brought nothing.
const FRUITLESS: u32 = 2 * CONNECTIONS as u32;
/// A request that ended with less than this of a longer block may have met a limit on what a
/// connection carries; `CAPPED` of them in a row, with no block coming whole between, are taken for
/// one. Where lines just break, one breaks this early about once in five times.
const CAPPED_UNDER: usize = 64 << 10;
const CAPPED: u32 = 5;
/// A piece is asked for this many times before its block goes back to the ones to ask for.
const PIECE_TRIES: u32 = 4;
/// The rest after a request that reached no server, so that being offline is not asked about over
/// and over at once.
const UNREACHED_REST: Duration = Duration::from_millis(500);
/// The largest block and manifest taken.
const MAX_BLOCK: u64 = 8 << 20;
const MAX_MANIFEST: u64 = 4 << 20;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub(crate) struct Manifest {
    /// Bytes of a block (a file's last may be shorter) and of its pieces, where it has them.
    #[serde(default)]
    block_bytes: Option<u64>,
    #[serde(default)]
    piece_bytes: Option<u64>,
    maps: HashMap<String, MapEntry>,
}

/// How files are cut: blocks of `block` bytes, in pieces of `piece`.
#[derive(Clone, Copy, Debug)]
struct Cut {
    block: u64,
    piece: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct MapEntry {
    files: HashMap<String, FileEntry>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct FileEntry {
    bytes: u64,
    sha256: String,
    blocks: Vec<String>,
}

/// Where a published file stands after `fetch`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Published {
    /// The published file is in the cache; whether it was downloaded just now.
    Ready { new: bool },
    /// None is published for this map; one in the cache is not to be used.
    Not,
    /// It could not be had; worth trying again, and the blocks that arrived are kept.
    Failed(String),
}

/// The service the files come from: `MTC_WORLD_SERVICE` when set (a local server).
fn service() -> String {
    std::env::var("MTC_WORLD_SERVICE").unwrap_or_else(|_| SERVICE.to_owned())
}

/// The manifest read from the service this run.
static MANIFEST: Mutex<Option<Arc<Manifest>>> = Mutex::new(None);
/// Held while it is asked for: the threads wanting files at start ask once.
static ASKING: Mutex<()> = Mutex::new(());
/// Reference counts for part paths in `parts/` currently held by active downloads, so concurrent
/// downloads sharing a block hash in the same cache do not remove it while another download still needs it.
static ACTIVE_PARTS: std::sync::OnceLock<Mutex<HashMap<PathBuf, usize>>> = std::sync::OnceLock::new();

/// The services whose connections were seen to carry only so much this run (`Job::meets_a_cap`).
static CAPPED_LINES: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();

fn capped_lines() -> MutexGuard<'static, HashSet<String>> {
    CAPPED_LINES.get_or_init(Mutex::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn line_is_capped(service: &str) -> bool {
    capped_lines().contains(service)
}

fn active_parts() -> MutexGuard<'static, HashMap<PathBuf, usize>> {
    ACTIVE_PARTS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Holds refcounts for one download's unique block part paths until the download completes or drops.
struct PartsHold {
    paths: Vec<PathBuf>,
}

impl PartsHold {
    fn acquire(parts: &Path, blocks: &[String]) -> Self {
        let mut unique: Vec<PathBuf> = Vec::new();
        let mut seen = HashSet::new();
        for sha in blocks {
            if seen.insert(sha.as_str()) {
                unique.push(parts.join(sha));
            }
        }
        let mut active = active_parts();
        for path in &unique {
            *active.entry(path.clone()).or_default() += 1;
        }
        Self { paths: unique }
    }

    /// Releases the hold and deletes blocks no other active download still needs.
    fn release_and_clean(mut self) {
        let paths = std::mem::take(&mut self.paths);
        let mut to_remove = Vec::new();
        {
            let mut active = active_parts();
            for path in paths {
                if let Some(count) = active.get_mut(&path) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        active.remove(&path);
                        to_remove.push(path);
                    }
                }
            }
        }
        for path in to_remove {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for PartsHold {
    fn drop(&mut self) {
        if self.paths.is_empty() {
            return;
        }
        let mut active = active_parts();
        for path in &self.paths {
            if let Some(count) = active.get_mut(path) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    active.remove(path);
                }
            }
        }
    }
}

fn read_this_run() -> Option<Arc<Manifest>> {
    MANIFEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// What is published: asked for once a run; when the service cannot be reached, again next time.
fn ask() -> Result<Arc<Manifest>, (String, Option<Manifest>)> {
    let _asking = ASKING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(read) = read_this_run() {
        return Ok(read);
    }
    let read = Arc::new(manifest(&crate::cache_dir(), &service())?);
    *MANIFEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(read.clone());
    Ok(read)
}

/// Makes the cache hold the published `file` of the map `slug`. An urgent one runs at once, a
/// background one gives way to it between blocks.
pub(crate) fn fetch(slug: &str, file: &str, kind: Kind, urgent: bool) -> Published {
    fetch_in(&crate::cache_dir(), &service(), ask().as_deref(), slug, file, kind, urgent)
}

/// Of the maps `slugs`, returns `(published_outdated, unpublished_stale)`:
/// - `published_outdated`: currently published in the manifest and missing or stale in the cache;
/// - `unpublished_stale`: no longer published in the manifest, with an obsolete cached copy on disk.
/// Both are empty when what is published is not known.
pub(crate) fn outdated<'a>(slugs: impl Iterator<Item = &'a str>, file: &str) -> (Vec<&'a str>, Vec<&'a str>) {
    let manifest = match ask() {
        Ok(m) => m,
        Err((_, Some(cached))) => Arc::new(cached),
        Err((e, None)) => {
            log::info!("Published map data: not reached ({e})");
            return (Vec::new(), Vec::new());
        }
    };
    outdated_in(&crate::cache_dir(), &manifest, slugs, file)
}

fn outdated_in<'a>(cache: &Path, manifest: &Manifest, slugs: impl Iterator<Item = &'a str>, file: &str) -> (Vec<&'a str>, Vec<&'a str>) {
    let mut published_outdated = Vec::new();
    let mut unpublished_stale = Vec::new();
    for slug in slugs {
        let published = manifest.maps.get(slug).and_then(|m| m.files.get(file)).map(|f| &f.sha256);
        let here = sha256_file(&cache.join(slug).join(file)).ok();
        match (published, here.as_ref()) {
            (Some(want), have) if have != Some(want) => published_outdated.push(slug),
            (None, Some(_)) => unpublished_stale.push(slug),
            _ => {}
        }
    }
    (published_outdated, unpublished_stale)
}

fn cached_manifest(cache: &Path) -> Option<Manifest> {
    serde_json::from_slice(&std::fs::read(cache.join(MANIFEST_FILE)).ok()?).ok()
}

/// The manifest from the service, kept in the cache; a service that has none publishes nothing.
/// `Err`: not reached (the cached one, when there is one, says what was published last).
fn manifest(cache: &Path, service: &str) -> Result<Manifest, (String, Option<Manifest>)> {
    let connections = Connections::to(service, 1);
    let url = format!("{service}/manifest.json");
    let bytes = match connections.fetch(&url, MAX_MANIFEST, &|_| {}) {
        Ok(bytes) => bytes,
        Err(Failure::Absent(_)) => return Ok(Manifest::default()),
        Err(e) => return Err((format!("{url}: {e}"), cached_manifest(cache))),
    };
    let parsed = serde_json::from_slice::<Manifest>(&bytes).map_err(|e| e.to_string()).and_then(|m| m.check().map(|()| m));
    let manifest = parsed.map_err(|e| (format!("{url}: {e}"), cached_manifest(cache)))?;
    if let Err(e) = write_whole(&cache.join(MANIFEST_FILE), &bytes) {
        log::warn!("Published map data: the manifest could not be kept ({e})");
    }
    manifest.drop_stray_parts(&cache.join(PARTS_DIR));
    Ok(manifest)
}

impl Manifest {
    /// Block names go into paths and addresses: only SHA-256s are taken.
    fn check(&self) -> Result<(), String> {
        let is_sha = |s: &String| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let files = || self.maps.values().flat_map(|m| m.files.values());
        if files().all(|f| is_sha(&f.sha256) && f.blocks.iter().all(is_sha)) { Ok(()) } else { Err("not a manifest of SHA-256 names".to_owned()) }
    }

    fn cut(&self) -> Option<Cut> {
        let (block, piece) = (self.block_bytes?, self.piece_bytes?);
        (piece > 0 && piece < block && block <= MAX_BLOCK).then_some(Cut { block, piece })
    }

    /// Removes the blocks left of downloads of files since published anew.
    fn drop_stray_parts(&self, parts: &Path) {
        let Ok(dir) = std::fs::read_dir(parts) else { return };
        let known: HashSet<&str> = self.maps.values().flat_map(|m| m.files.values()).flat_map(|f| &f.blocks).map(String::as_str).collect();
        let in_use: HashSet<PathBuf> = active_parts().keys().cloned().collect();
        for entry in dir.flatten() {
            let path = entry.path();
            if !in_use.contains(&path) && !entry.file_name().to_str().is_some_and(|name| known.contains(name)) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

fn fetch_in(cache: &Path, service: &str, manifest: Result<&Manifest, &(String, Option<Manifest>)>, slug: &str, file: &str, kind: Kind, urgent: bool) -> Published {
    let (manifest, unreached) = match manifest {
        Ok(m) => (m, None),
        Err((e, Some(m))) => (m, Some(e)),
        Err((e, None)) => return Published::Failed(e.clone()),
    };
    let Some(entry) = manifest.maps.get(slug).and_then(|m| m.files.get(file)) else {
        return match unreached {
            Some(e) => Published::Failed(e.clone()),
            None => Published::Not,
        };
    };
    let path = cache.join(slug).join(file);
    let in_place = || sha256_file(&path).is_ok_and(|sha| sha == entry.sha256);
    if in_place() {
        return Published::Ready { new: false };
    }
    if let Some(e) = unreached {
        return Published::Failed(e.clone());
    }
    let Some(_claim) = net::claim(&path, urgent) else {
        return if in_place() { Published::Ready { new: true } } else { Published::Failed("downloaded at the same time elsewhere, and that failed".into()) };
    };
    if in_place() {
        return Published::Ready { new: false };
    }
    let result = download(service, &cache.join(PARTS_DIR), entry, manifest.cut(), &path, urgent);
    net::note_file(kind, result.is_ok());
    match result {
        Ok(()) => Published::Ready { new: true },
        Err(e) => Published::Failed(format!("{slug}/{file}: {e}")),
    }
}

/// A file's blocks on their way.
struct Job {
    service: String,
    parts: PathBuf,
    blocks: Vec<String>,
    /// The file's size, and how its blocks are cut into pieces where they are.
    bytes: u64,
    cut: Option<Cut>,
    connections: Connections,
    /// For the pieces: each over a connection of its own.
    singles: Connections,
    urgent: bool,
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    /// Blocks to ask for.
    waiting: VecDeque<usize>,
    /// Blocks asked for and when the connection last brought something; a block may be asked for
    /// twice at once.
    asked: Vec<Asked>,
    arrived: Vec<bool>,
    left: usize,
    /// Requests in a row that brought nothing.
    fruitless: u32,
    /// Those in a row that ended early (`CAPPED_UNDER`), and when the first of them did.
    early: Option<(u32, Instant)>,
    again: u32,
    /// Why the download was given up.
    failed: Option<String>,
    transfer: Option<net::Transfer>,
}

struct Asked {
    request: u64,
    block: usize,
    heard: Instant,
}

impl Job {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The next block for a free connection and the request's number: one not asked for yet, else
    /// one that every connection asked for it is stalling on (the first to bring it wins). `None`
    /// once nothing is left to do.
    fn next(&self) -> Option<(usize, u64)> {
        static REQUESTS: AtomicU64 = AtomicU64::new(0);
        let mut s = self.state();
        loop {
            if s.left == 0 || s.failed.is_some() {
                return None;
            }
            let stalling = |s: &State| {
                let stuck = |block: usize| s.asked.iter().filter(|a| a.block == block).all(|a| a.heard.elapsed() >= net::STALL);
                s.asked.iter().map(|a| a.block).find(|&b| !s.arrived[b] && stuck(b))
            };
            let next = match s.waiting.pop_front() {
                Some(i) => Some(i),
                None => stalling(&s).inspect(|_| s.again += 1),
            };
            if let Some(block) = next {
                let request = REQUESTS.fetch_add(1, Ordering::Relaxed);
                s.asked.push(Asked { request, block, heard: Instant::now() });
                return Some((block, request));
            }
            s = self.changed.wait_timeout(s, Duration::from_secs(1)).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
    }

    /// One connection: block after block until nothing is left.
    fn work(&self) {
        loop {
            if !self.urgent {
                net::give_way();
            }
            let Some((i, request)) = self.next() else { return };
            let started = Instant::now();
            let got = Cell::new(0);
            let heard = |bytes: usize| {
                got.set(bytes);
                if let Some(a) = self.state().asked.iter_mut().find(|a| a.request == request) {
                    a.heard = Instant::now();
                }
            };
            let cut = self.cut.filter(|_| line_is_capped(&self.service));
            let result = match cut {
                Some(cut) => self.pieces(i, cut, &|| heard(0)),
                None => self.connections.fetch(&format!("{}/blocks/{}", self.service, self.blocks[i]), MAX_BLOCK, &heard),
            };
            let result = result.and_then(|bytes| self.checked(i, bytes));
            let mut s = self.state();
            s.asked.retain(|a| a.request != request);
            let mut rest = false;
            // Written with the state held, and only while the download still needs this block:
            // once the file is put together or given up, detached threads must not leave stray parts.
            let first = !s.arrived[i] && s.failed.is_none() && s.left > 0;
            match result.and_then(|bytes| if first { self.keep(&self.blocks[i], &bytes) } else { Ok(0) }) {
                _ if !first => {}
                Ok(bytes) => {
                    s.arrived[i] = true;
                    s.left -= 1;
                    s.fruitless = 0;
                    s.early = None;
                    if let Some(transfer) = s.transfer.as_mut() {
                        transfer.add(bytes);
                    }
                }
                Err(_) if self.cut.is_some() && cut.is_none() && self.meets_a_cap(&mut s, got.get(), started) => {
                    s.fruitless = 0;
                    if !s.asked.iter().any(|a| a.block == i) {
                        s.again += 1;
                        s.waiting.push_back(i);
                    }
                }
                Err(e) => {
                    s.fruitless += 1;
                    rest = matches!(e, Failure::NotConnected(_));
                    // A block the service no longer has: the file was published anew.
                    if s.fruitless >= FRUITLESS || matches!(e, Failure::Absent(_)) {
                        s.failed.get_or_insert_with(|| e.to_string());
                    } else if !s.asked.iter().any(|a| a.block == i) {
                        s.again += 1;
                        s.waiting.push_back(i);
                    }
                }
            }
            drop(s);
            self.changed.notify_all();
            if rest {
                std::thread::sleep(UNREACHED_REST);
            }
        }
    }

    fn checked(&self, i: usize, bytes: Vec<u8>) -> Result<Vec<u8>, Failure> {
        let sha = &self.blocks[i];
        if sha256_hex(&bytes) == *sha { Ok(bytes) } else { Err(Failure::Other(format!("block {sha} came damaged"))) }
    }

    /// Whether a block's request made at `started` that failed after `got` bytes shows, with those
    /// before it, that the connections carry only so much: from then on this service's blocks are
    /// fetched in pieces. One made after an earlier one ended has to end early too: the network
    /// dropping once ends all those under way together.
    fn meets_a_cap(&self, s: &mut State, got: usize, started: Instant) -> bool {
        if line_is_capped(&self.service) {
            return true;
        }
        // One that brought nothing at all says neither.
        match got {
            0 => {}
            1..CAPPED_UNDER => s.early = Some(s.early.map_or((1, Instant::now()), |(n, first)| (n + 1, first))),
            _ => s.early = None,
        }
        if !s.early.is_some_and(|(n, first)| n >= CAPPED && started > first) {
            return false;
        }
        log::info!("Published map data: {CAPPED} connections in a row ended early, the last after {:.0} KB: fetching the blocks in pieces, one a connection", got as f64 / 1024.0);
        capped_lines().insert(self.service.clone());
        true
    }

    /// Block `i` from its pieces.
    fn pieces(&self, i: usize, cut: Cut, heard: &dyn Fn()) -> Result<Vec<u8>, Failure> {
        let length = self.bytes.saturating_sub(i as u64 * cut.block).min(cut.block);
        let mut bytes = Vec::with_capacity(length as usize);
        for k in 0..length.div_ceil(cut.piece) {
            let url = format!("{}/pieces/{}/{k}", self.service, self.blocks[i]);
            let mut tries = 1;
            bytes.extend(loop {
                match self.singles.fetch(&url, cut.piece, &|_| heard()) {
                    Ok(piece) => break piece,
                    Err(e) if tries == PIECE_TRIES || matches!(e, Failure::Absent(_)) => return Err(e),
                    Err(e) if self.over(i) => return Err(e),
                    Err(_) => tries += 1,
                }
            });
        }
        Ok(bytes)
    }

    /// Whether block `i` is no longer needed: here over another connection, or the download over.
    fn over(&self, i: usize) -> bool {
        let s = self.state();
        s.arrived[i] || s.failed.is_some()
    }

    /// Puts a block among the parts; its size.
    fn keep(&self, sha: &str, bytes: &[u8]) -> Result<u64, Failure> {
        let part = self.parts.join(sha);
        let partial = crate::part_path(&part);
        if let Err(e) = std::fs::write(&partial, bytes) {
            let _ = std::fs::remove_file(&partial);
            return Err(Failure::Other(format!("{}: {e}", part.display())));
        }
        if let Err(e) = std::fs::rename(&partial, &part) {
            let _ = std::fs::remove_file(&partial);
            // Another concurrent download sharing this block hash may already have put the
            // verified part in place (or hold it open for reading on Windows).
            if sha256_file(&part).is_ok_and(|have| have == sha) {
                return Ok(bytes.len() as u64);
            }
            return Err(Failure::Other(format!("{}: {e}", part.display())));
        }
        Ok(bytes.len() as u64)
    }
}

/// Downloads the blocks of `entry` not among the `parts` yet and puts the file together at `path`.
fn download(service: &str, parts: &Path, entry: &FileEntry, cut: Option<Cut>, path: &Path, urgent: bool) -> io::Result<()> {
    std::fs::create_dir_all(parts)?;
    let hold = PartsHold::acquire(parts, &entry.blocks);
    let mut arrived = vec![false; entry.blocks.len()];
    let mut transfer = net::Transfer::start(entry.bytes);
    let mut kept = 0;
    for (i, sha) in entry.blocks.iter().enumerate() {
        let part = parts.join(sha);
        // Checked again: the machine may have gone down while it was written.
        if sha256_file(&part).is_ok_and(|have| have == *sha) {
            arrived[i] = true;
            kept += 1;
            transfer.add(std::fs::metadata(&part)?.len());
        }
    }
    let waiting: VecDeque<usize> = (0..arrived.len()).filter(|&i| !arrived[i]).collect();
    let (left, started) = (waiting.len(), Instant::now());
    let job = Arc::new(Job {
        service: service.to_owned(),
        parts: parts.to_path_buf(),
        blocks: entry.blocks.clone(),
        bytes: entry.bytes,
        cut,
        connections: Connections::to(service, CONNECTIONS),
        singles: Connections::to(service, 0),
        urgent,
        state: Mutex::new(State { waiting, asked: Vec::new(), arrived, left, fruitless: 0, early: None, again: 0, failed: None, transfer: Some(transfer) }),
        changed: Condvar::new(),
    });
    // Threads of their own, not joined: one stalling on a block another has brought may take its
    // time to notice, and the file does not wait for it. All of them for a few blocks too: those
    // without one stand by for the blocks the others stall on.
    for _ in 0..if left > 0 { CONNECTIONS } else { 0 } {
        let job = job.clone();
        std::thread::Builder::new().name("map-blocks".into()).spawn(move || job.work())?;
    }
    let (again, missing, failed) = {
        let mut s = job.state();
        while s.left > 0 && s.failed.is_none() {
            s = job.changed.wait(s).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        let _ = s.transfer.take();
        (s.again, s.left, s.failed.clone())
    };
    net::note_blocks((left - missing) as u32, again, kept);
    let name = || path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if missing > 0 {
        let e = failed.unwrap_or_default();
        log::info!("Published map data: {} stopped with {} of {} blocks here ({again} asked for again): {e}", name(), entry.blocks.len() - missing, entry.blocks.len());
        return Err(io::Error::other(format!("{missing} of {} blocks missing: {e}", entry.blocks.len())));
    }
    put_together(parts, entry, path)?;
    hold.release_and_clean();
    log::info!(
        "Published map data: {} whole, {:.1} MB in {:.1} s ({left} blocks fetched, {again} asked for again, {kept} from an earlier download)",
        name(),
        entry.bytes as f64 / 1e6,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// The file from its blocks, checked as a whole before it takes its place; the blocks go.
fn put_together(parts: &Path, entry: &FileEntry, path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("cache folder"))?;
    let partial = crate::part_path(path);
    let mut out = File::create(&partial)?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    for sha in &entry.blocks {
        let bytes = std::fs::read(parts.join(sha))?;
        context.update(&bytes);
        out.write_all(&bytes)?;
    }
    out.sync_all()?;
    drop(out);
    if hex(context.finish().as_ref()) != entry.sha256 {
        let _ = std::fs::remove_file(&partial);
        return Err(io::Error::other("the blocks do not make the published file"));
    }
    std::fs::rename(&partial, path)?;
    Ok(())
}

fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("cache folder"))?;
    let partial = crate::part_path(path);
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicBool;

    /// What the test service does with a request, by path and how often it was asked before.
    enum Answer {
        Whole(Vec<u8>),
        /// The head and half the body, then the connection is cut.
        Cut(Vec<u8>),
        /// The head and half the body, then nothing for as long as the service runs.
        Hang(Vec<u8>),
        None404,
    }

    struct Service {
        url: String,
        asked: Arc<Mutex<Vec<String>>>,
        /// Connections made.
        connections: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
    }

    impl Service {
        /// Answers by `answer(path, times asked before)`, connections kept open as a real one does.
        fn start(answer: impl Fn(&str, usize) -> Answer + Send + Sync + 'static) -> Self {
            Self::carrying(usize::MAX, answer)
        }

        /// As `start`, a connection carrying `most` bytes and then ending, whatever is asked on it.
        fn carrying(most: usize, answer: impl Fn(&str, usize) -> Answer + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let (asked, stop) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
            let connections = Arc::new(AtomicU64::new(0));
            let (answer, log, ended, count) = (Arc::new(answer), asked.clone(), stop.clone(), connections.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    if ended.load(Ordering::Relaxed) {
                        return;
                    }
                    count.fetch_add(1, Ordering::Relaxed);
                    let (answer, log, ended) = (answer.clone(), log.clone(), ended.clone());
                    std::thread::spawn(move || serve(stream, most, &*answer, &log, &ended));
                }
            });
            Self { url, asked, connections, stop }
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Drop for Service {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
        }
    }

    fn serve(stream: TcpStream, mut most: usize, answer: &dyn Fn(&str, usize) -> Answer, log: &Mutex<Vec<String>>, ended: &AtomicBool) {
        let mut reader = BufReader::new(stream);
        loop {
            let mut first = String::new();
            if reader.read_line(&mut first).unwrap_or(0) == 0 {
                return;
            }
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let path = first.split_whitespace().nth(1).unwrap_or("").to_owned();
            let before = {
                let mut log = log.lock().unwrap();
                log.push(path.clone());
                log.iter().filter(|p| **p == path).count() - 1
            };
            let out = reader.get_mut();
            let head = |n: usize| format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n");
            match answer(&path, before) {
                Answer::Whole(body) => {
                    let mut all = head(body.len()).into_bytes();
                    all.extend(body);
                    let _ = out.write_all(&all[..all.len().min(most)]);
                    if all.len() > most {
                        return;
                    }
                    most -= all.len();
                }
                Answer::Cut(body) => {
                    let _ = out.write_all(head(body.len()).as_bytes()).and_then(|()| out.write_all(&body[..body.len() / 2]));
                    return;
                }
                Answer::Hang(body) => {
                    let _ = out.write_all(head(body.len()).as_bytes()).and_then(|()| out.write_all(&body[..body.len() / 2]));
                    while !ended.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    return;
                }
                Answer::None404 => {
                    let _ = out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                }
            }
        }
    }

    const BLOCK: usize = 1000;

    fn file(seed: u32, bytes: usize) -> Vec<u8> {
        (0..bytes as u32).map(|k| (k.wrapping_add(seed << 20).wrapping_mul(2_654_435_761) >> 13) as u8).collect()
    }

    fn entry(data: &[u8]) -> FileEntry {
        FileEntry { bytes: data.len() as u64, sha256: sha256_hex(data), blocks: data.chunks(BLOCK).map(sha256_hex).collect() }
    }

    fn publishing(files: &[(&str, &[u8])]) -> Manifest {
        Manifest { block_bytes: Some(BLOCK as u64), piece_bytes: None, maps: files.iter().map(|(slug, data)| ((*slug).to_owned(), MapEntry { files: HashMap::from([("world.bin".to_owned(), entry(data))]) })).collect() }
    }

    /// The block a path asks for.
    fn block_of(data: &[u8], path: &str) -> Option<(usize, Vec<u8>)> {
        let sha = path.strip_prefix("/blocks/")?;
        data.chunks(BLOCK).enumerate().find(|(_, b)| sha256_hex(b) == sha).map(|(i, b)| (i, b.to_vec()))
    }

    fn cache(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mtc-published-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn get(cache: &Path, service: &Service, manifest: &Manifest, slug: &str) -> Published {
        fetch_in(cache, &service.url, Ok(manifest), slug, "world.bin", Kind::World, true)
    }

    #[test]
    fn a_download_cut_short_goes_on_with_the_blocks_it_lacks() {
        let data = file(1, 20 * BLOCK + 345);
        let manifest = publishing(&[("hill", &data)]);
        let cache = cache("resume");
        // The service goes away after eight blocks: from then on every connection is cut.
        let (served, all) = (Arc::new(AtomicU64::new(0)), data.clone());
        let service = Service::start(move |path, _| match block_of(&all, path) {
            Some((_, b)) if served.fetch_add(1, Ordering::Relaxed) < 8 => Answer::Whole(b),
            Some((_, b)) => Answer::Cut(b),
            None => Answer::None404,
        });
        assert!(matches!(get(&cache, &service, &manifest, "hill"), Published::Failed(_)));
        assert!(!cache.join("hill/world.bin").exists());
        let kept: HashSet<String> = std::fs::read_dir(cache.join(PARTS_DIR)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.len() == 64).collect();
        assert_eq!(kept.len(), 8);
        drop(service);
        // One of the kept blocks was not written out whole when the machine went down.
        let torn = kept.iter().next().unwrap().clone();
        std::fs::write(cache.join(PARTS_DIR).join(&torn), b"half a blo").unwrap();

        let all = data.clone();
        let service = Service::start(move |path, _| block_of(&all, path).map_or(Answer::None404, |(_, b)| Answer::Whole(b)));
        assert_eq!(get(&cache, &service, &manifest, "hill"), Published::Ready { new: true });
        assert_eq!(std::fs::read(cache.join("hill/world.bin")).unwrap(), data);
        let asked: HashSet<String> = service.asked().iter().map(|p| p.trim_start_matches("/blocks/").to_owned()).collect();
        assert_eq!(asked.len(), service.asked().len(), "no block twice");
        assert_eq!(asked.len(), 21 - 7, "only what was not here");
        assert!(asked.contains(&torn) && asked.intersection(&kept).count() == 1);
        assert_eq!(std::fs::read_dir(cache.join(PARTS_DIR)).unwrap().count(), 0, "the blocks go once the file is whole");
        // In place: nothing is asked for.
        assert_eq!(get(&cache, &service, &manifest, "hill"), Published::Ready { new: false });
        assert_eq!(service.asked().len(), 14);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn blocks_cut_or_damaged_are_fetched_again() {
        let data = file(2, 9 * BLOCK);
        let manifest = publishing(&[("hill", &data)]);
        let cache = cache("again");
        let all = data.clone();
        let service = Service::start(move |path, before| match block_of(&all, path) {
            Some((i, b)) if i % 3 == 0 && before < 2 => Answer::Cut(b),
            Some((4, mut b)) if before == 0 => {
                b[17] ^= 1;
                Answer::Whole(b)
            }
            Some((_, b)) => Answer::Whole(b),
            None => Answer::None404,
        });
        assert_eq!(get(&cache, &service, &manifest, "hill"), Published::Ready { new: true });
        assert_eq!(std::fs::read(cache.join("hill/world.bin")).unwrap(), data);
        assert_eq!(service.asked().len(), 9 + 3 * 2 + 1);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_block_one_connection_hangs_on_is_fetched_over_another() {
        let data = file(3, 7 * BLOCK);
        let manifest = publishing(&[("hill", &data)]);
        let cache = cache("hang");
        let all = data.clone();
        let service = Service::start(move |path, before| match block_of(&all, path) {
            Some((2, b)) if before == 0 => Answer::Hang(b),
            Some((_, b)) => Answer::Whole(b),
            None => Answer::None404,
        });
        let started = Instant::now();
        assert_eq!(get(&cache, &service, &manifest, "hill"), Published::Ready { new: true });
        let took = started.elapsed();
        assert!(took >= net::STALL && took < Duration::from_secs(15), "{took:?}: not the read timeout's 30 s");
        assert_eq!(std::fs::read(cache.join("hill/world.bin")).unwrap(), data);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_block_hung_on_twice_is_asked_for_a_third_time_and_one_that_came_no_more() {
        let data = file(6, 8 * BLOCK);
        let manifest = publishing(&[("hill", &data)]);
        let cache = cache("hang-twice");
        let all = data.clone();
        let service = Service::start(move |path, before| match block_of(&all, path) {
            Some((2, b)) if before == 0 => Answer::Hang(b),
            Some((5, b)) if before < 2 => Answer::Hang(b),
            Some((_, b)) => Answer::Whole(b),
            None => Answer::None404,
        });
        let started = Instant::now();
        assert_eq!(get(&cache, &service, &manifest, "hill"), Published::Ready { new: true });
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
        assert_eq!(std::fs::read(cache.join("hill/world.bin")).unwrap(), data);
        // Block 2 came over the second connection while its first still hung: not asked for again.
        let times = |i: usize| service.asked().iter().filter(|p| p.ends_with(&sha256_hex(&data[i * BLOCK..(i + 1) * BLOCK]))).count();
        assert_eq!((0..8).map(times).collect::<Vec<_>>(), [1, 1, 2, 1, 1, 3, 1, 1]);
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// A network that lets a connection carry 700 bytes: no block of 1000 comes through, every
    /// piece of 300 does, one a connection.
    #[test]
    fn where_connections_carry_only_so_much_the_blocks_come_in_pieces() {
        const PIECE: usize = 300;
        // The last block is shorter, and still too long for one connection with its head.
        let data = file(8, 9 * BLOCK + 690);
        let manifest = Manifest { piece_bytes: Some(PIECE as u64), ..publishing(&[("hill", &data), ("lake", &data)]) };
        let cache = cache("capped");
        let all = data.clone();
        let service = Service::carrying(700, move |path, _| {
            let piece = path.strip_prefix("/pieces/").and_then(|p| p.split_once('/')).map(|(sha, k)| (sha.to_owned(), k.parse::<usize>().unwrap()));
            match piece {
                Some((sha, k)) => block_of(&all, &format!("/blocks/{sha}")).and_then(|(_, b)| b.chunks(PIECE).nth(k).map(|p| Answer::Whole(p.to_vec()))).unwrap_or(Answer::None404),
                None => block_of(&all, path).map_or(Answer::None404, |(_, b)| Answer::Whole(b)),
            }
        });
        assert_eq!(get(&cache, &service, &manifest, "hill"), Published::Ready { new: true });
        assert_eq!(std::fs::read(cache.join("hill/world.bin")).unwrap(), data);
        // Each piece once: 9 blocks of 4 and a last of 3.
        let pieces = |s: &Service| s.asked().iter().filter(|p| p.starts_with("/pieces/")).count();
        assert_eq!(service.asked().iter().filter(|p| p.starts_with("/pieces/")).collect::<HashSet<_>>().len(), 9 * 4 + 3);
        // The next file goes in pieces from the start.
        let before = service.asked().len();
        assert_eq!(get(&cache, &service, &manifest, "lake"), Published::Ready { new: true });
        assert!(service.asked()[before..].iter().all(|p| p.starts_with("/pieces/")), "{:?}", &service.asked()[before..]);
        assert!(service.connections.load(Ordering::Relaxed) >= pieces(&service) as u64, "a connection for each piece");
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// The network dropping as a download starts cuts all its connections at once: no sign of a line
    /// that carries only so much.
    #[test]
    fn connections_cut_all_together_keep_to_the_blocks() {
        let data = file(10, 14 * BLOCK);
        let manifest = Manifest { piece_bytes: Some(300), ..publishing(&[("hill", &data)]) };
        let cache = cache("dropped");
        let all = data.clone();
        let (asked, under_way) = (AtomicU64::new(0), std::sync::Barrier::new(CONNECTIONS));
        let service = Service::start(move |path, _| match block_of(&all, path) {
            Some((_, b)) if asked.fetch_add(1, Ordering::Relaxed) < CONNECTIONS as u64 => {
                under_way.wait();
                Answer::Cut(b)
            }
            Some((_, b)) => Answer::Whole(b),
            None => Answer::None404,
        });
        assert_eq!(get(&cache, &service, &manifest, "hill"), Published::Ready { new: true });
        assert!(service.asked().iter().all(|p| p.starts_with("/blocks/")), "{:?}", service.asked());
        assert_eq!(std::fs::read(cache.join("hill/world.bin")).unwrap(), data);
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// Lines that break now and then keep fetching whole blocks, pieces published or not.
    #[test]
    fn a_line_that_breaks_now_and_then_keeps_to_the_blocks() {
        let data = file(9, 12 * BLOCK);
        let manifest = Manifest { piece_bytes: Some(300), ..publishing(&[("hill", &data)]) };
        let cache = cache("breaking");
        let all = data.clone();
        let service = Service::start(move |path, before| match block_of(&all, path) {
            Some((i, b)) if i % 4 == 1 && before == 0 => Answer::Cut(b),
            Some((_, b)) => Answer::Whole(b),
            None => Answer::None404,
        });
        assert_eq!(get(&cache, &service, &manifest, "hill"), Published::Ready { new: true });
        assert!(service.asked().iter().all(|p| p.starts_with("/blocks/")));
        assert_eq!(std::fs::read(cache.join("hill/world.bin")).unwrap(), data);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn what_is_published_decides_what_is_used() {
        let (old, new) = (file(4, 3 * BLOCK), file(5, 3 * BLOCK));
        let cache = cache("manifest");
        let manifest_text = serde_json::to_vec(&publishing(&[("hill", &new)])).unwrap();
        std::fs::create_dir_all(cache.join("hill")).unwrap();
        std::fs::create_dir_all(cache.join(PARTS_DIR)).unwrap();
        std::fs::write(cache.join("hill/world.bin"), &old).unwrap();
        std::fs::write(cache.join(PARTS_DIR).join(sha256_hex(b"of a file since replaced")), b"x").unwrap();

        // Never reached: nothing is known of what is published.
        let Err(unreached) = manifest(&cache, "http://127.0.0.1:1") else { panic!("no service there") };
        assert!(unreached.1.is_none());

        let (text, all) = (manifest_text.clone(), new.clone());
        let service = Service::start(move |path, _| match path {
            "/manifest.json" => Answer::Whole(text.clone()),
            _ => block_of(&all, path).map_or(Answer::None404, |(_, b)| Answer::Whole(b)),
        });
        let read = manifest(&cache, &service.url).unwrap();
        assert_eq!(std::fs::read_dir(cache.join(PARTS_DIR)).unwrap().count(), 0, "the stray block is gone");
        // The map was published anew: the one here is replaced. A map not published has none.
        assert_eq!(get(&cache, &service, &read, "hill"), Published::Ready { new: true });
        assert_eq!(std::fs::read(cache.join("hill/world.bin")).unwrap(), new);
        assert_eq!(get(&cache, &service, &read, "valley"), Published::Not);

        // Out of reach, the manifest read last vouches for what is here, and only for that.
        let away = manifest(&cache, "http://127.0.0.1:1").unwrap_err();
        let offline = |slug: &str| fetch_in(&cache, "http://127.0.0.1:1", Err(&away), slug, "world.bin", Kind::World, true);
        assert_eq!(offline("hill"), Published::Ready { new: false });
        std::fs::write(cache.join("hill/world.bin"), &old).unwrap();
        assert!(matches!(offline("hill"), Published::Failed(_)));

        // A service with no manifest publishes nothing.
        let empty = Service::start(|_, _| Answer::None404);
        assert!(manifest(&cache, &empty.url).unwrap().maps.is_empty());
        // Names that are not SHA-256s are not taken for files.
        let odd = Service::start(|_, _| Answer::Whole(br#"{"maps":{"hill":{"files":{"world.bin":{"bytes":1,"sha256":"..","blocks":["../../x"]}}}}}"#.to_vec()));
        assert!(manifest(&cache, &odd.url).is_err());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn outdated_separates_published_updates_from_unpublished_stale_files() {
        let data = file(1, 2 * BLOCK);
        let manifest = publishing(&[("active-missing", &data), ("active-fresh", &data)]);
        let cache = cache("outdated-split");
        std::fs::create_dir_all(cache.join("active-fresh")).unwrap();
        std::fs::write(cache.join("active-fresh/world.bin"), &data).unwrap();
        std::fs::create_dir_all(cache.join("retired-stale")).unwrap();
        std::fs::write(cache.join("retired-stale/world.bin"), b"removed from manifest").unwrap();

        let (pub_out, unpub_stale) = outdated_in(
            &cache,
            &manifest,
            ["active-missing", "active-fresh", "retired-stale", "retired-absent"].into_iter(),
            "world.bin",
        );
        assert_eq!(pub_out, vec!["active-missing"]);
        assert_eq!(unpub_stale, vec!["retired-stale"]);
        let _ = std::fs::remove_dir_all(&cache);
    }
}
