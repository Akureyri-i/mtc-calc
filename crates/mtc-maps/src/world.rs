//! A map as a shell meets it: the bare ground, the water over it, and everything that can stop a
//! shell, each thing with what it is and whether it can be destroyed. One file a map (`WORLD_FILE`,
//! laid out as `tools/data-host/world.py` says), in the game's own studs; `World` takes normalised
//! map positions and gives metres.
//!
//! The ground is a table of blocks 64 studs across, each with its heights every 2, 4, 8 or 16 studs,
//! the coarsest that keeps them within 2 cm, none where the map has no ground. It is unpacked once
//! into a copy beside the file (`WORLD_RAW_FILE`) that is mapped into memory, so only the blocks a
//! shot passes over take memory. The obstacles are small and are kept unpacked.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;
use serde::Deserialize;

use crate::hits::{Grid, extent};
use crate::{METRES_PER_STUD, MapInfo, Published, cache_dir, sha256_hex};

/// A map's ground, water and obstacles, packed, as published (`fetch_world`).
pub const WORLD_FILE: &str = "world.bin";
/// The ground and water of `WORLD_FILE` unpacked: `RAW_MAGIC`, the SHA-256 of the file they came
/// from, then per table its step and first value of each block, and the values.
const WORLD_RAW_FILE: &str = "world.raw";
const MAGIC: &[u8; 4] = b"MTCW";
const VERSION: u32 = 1;
const RAW_MAGIC: &[u8; 8] = b"MTCWRAW1";
/// No ground (no water) at a point.
const HOLE: u16 = u16::MAX;
/// The largest section taken, unpacked: the ground of the largest map (23 000 studs across) every
/// 2 studs is 280 MB, and none is that rough all over.
const MAX_SECTION: u32 = 300 << 20;

#[derive(Debug, Deserialize)]
struct Info {
    place_version: u32,
    frame: Frame,
    ground: TableInfo,
    water: Option<TableInfo>,
    models: Vec<Model>,
}

/// The square the map shows, in world coordinates (studs): its top left corner and its side.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub z: f64,
    pub size: f64,
}

#[derive(Clone, Debug, Deserialize)]
struct TableInfo {
    block: u32,
    across: u32,
    down: u32,
    base: f64,
    unit: f64,
}

/// What an object is.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ThingKind {
    Tree,
    Fence,
    Wreck,
    House,
    Barn,
    Garage,
    Fortification,
    Truck,
    Sign,
    /// The buildings and floors of a side's base.
    Base,
    Road,
    Plant,
    /// The invisible walls around the map.
    Border,
    #[serde(other)]
    Other,
}

/// A kind of object of the map: what it is, and how a tree of it looks.
#[derive(Clone, Debug, Deserialize)]
pub struct Model {
    pub name: String,
    pub kind: ThingKind,
    /// A shell can destroy it, so it may be gone.
    pub destructible: bool,
    /// The outline a tree is drawn with.
    #[serde(default)]
    pub look: Option<String>,
    #[serde(default)]
    pub crown: Option<Crown>,
}

/// A tree's crown from its trunk's height h (the trunk is what stops a shell, the crown does not):
/// `width_m` + `width_of_h` h across, from `bottom` h to `top` h above the trunk's foot.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Crown {
    pub width_m: f64,
    pub width_of_h: f64,
    pub bottom: f64,
    pub top: f64,
}

/// What a part's collision is: a box, a wedge (the box's lower half under its slope) or one of the
/// table's shapes, a group of boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Box,
    Wedge,
    Shape(u16),
}

/// A part a shell can hit, in world coordinates (studs).
#[derive(Clone, Debug)]
pub struct Part {
    pub object: u32,
    pub form: Form,
    pub centre: [f32; 3],
    /// The part's own axes in the world, one a column (the matrix row by row).
    pub rotation: [[f32; 3]; 3],
    pub half: [f32; 3],
}

/// A collision shape: boxes in the shape's own axes, each by its two corners from the centre (studs).
#[derive(Clone, Debug)]
pub struct Shape {
    pub boxes: Vec<[[f32; 3]; 2]>,
}

/// Everything on the map a shell can hit.
#[derive(Clone, Debug)]
pub struct Obstacles {
    pub models: Vec<Model>,
    /// Each object's model.
    pub objects: Vec<u16>,
    pub shapes: Vec<Shape>,
    pub parts: Vec<Part>,
    pub(crate) grid: Grid,
    top: f64,
}

impl Obstacles {
    fn new(models: Vec<Model>, objects: Vec<u16>, shapes: Vec<Shape>, parts: Vec<Part>) -> Self {
        let tops = parts.iter().map(|p| f64::from(p.centre[1] + extent(p)[1]));
        let top = tops.fold(f64::NEG_INFINITY, f64::max);
        Self { grid: Grid::of(&parts), models, objects, shapes, parts, top }
    }

    /// The highest point of anything on the map (studs).
    pub(crate) fn top(&self) -> f64 {
        self.top
    }

    /// The model of the object a part belongs to.
    pub fn model(&self, part: &Part) -> &Model {
        &self.models[usize::from(self.objects[part.object as usize])]
    }
}

/// Heights over the map in blocks, mapped from the raw copy.
#[derive(Clone, Debug)]
struct Table {
    raw: Arc<Mmap>,
    info: TableInfo,
    /// Where the blocks' steps, their first values' positions and the values begin in the copy.
    steps: usize,
    firsts: usize,
    values: usize,
    /// The highest of the values (studs); infinitely low without any.
    high: f64,
}

impl Table {
    fn blocks(&self) -> usize {
        self.info.across as usize * self.info.down as usize
    }

    fn value(&self, at: usize) -> Option<f64> {
        let k = self.values + 2 * at;
        let v = u16::from_le_bytes([self.raw[k], self.raw[k + 1]]);
        (v != HOLE).then(|| self.info.base + self.info.unit * f64::from(v))
    }

    /// The four points around (`x`, `z`) studs from the map's corner, with their weights; `None` in
    /// a block without any. Beyond the table its edge stands in.
    fn around(&self, x: f64, z: f64) -> Option<[(f64, Option<f64>); 4]> {
        if !x.is_finite() || !z.is_finite() || self.info.across == 0 || self.info.down == 0 || self.info.block == 0 {
            return None;
        }
        let block = f64::from(self.info.block);
        let place = |t: f64, n: u32| {
            let t = t.clamp(0.0, f64::from(n) * block);
            let b = ((t / block) as u32).min(n - 1);
            (b as usize, t - f64::from(b) * block)
        };
        let ((bx, x), (bz, z)) = (place(x, self.info.across), place(z, self.info.down));
        let b = bz * self.info.across as usize + bx;
        let step = u32::from(self.raw[self.steps + b]);
        if step == 0 {
            return None;
        }
        let k = self.firsts + 4 * b;
        let first = u32::from_le_bytes([self.raw[k], self.raw[k + 1], self.raw[k + 2], self.raw[k + 3]]) as usize;
        let side = (self.info.block / step) as usize;
        let cell = |t: f64| {
            let t = t / f64::from(step);
            let i = (t as usize).min(side - 1);
            (i, t - i as f64)
        };
        let ((i, fx), (j, fz)) = (cell(x), cell(z));
        let at = |di: usize, dj: usize| self.value(first + (j + dj) * (side + 1) + i + di);
        Some([((1.0 - fx) * (1.0 - fz), at(0, 0)), (fx * (1.0 - fz), at(1, 0)), ((1.0 - fx) * fz, at(0, 1)), (fx * fz, at(1, 1))])
    }

    /// The height at (`x`, `z`) studs from the map's corner, between its points; beside a hole from
    /// the points there are, none where the nearest point has none.
    fn height(&self, x: f64, z: f64) -> Option<f64> {
        let around = self.around(x, z)?;
        let nearest = around.iter().max_by(|a, b| a.0.total_cmp(&b.0)).expect("four points");
        nearest.1?;
        let (sum, weight) = around.iter().filter_map(|&(w, h)| Some((w * h?, w))).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        Some(sum / weight)
    }
}

/// A map's ground, water and obstacles.
#[derive(Clone, Debug)]
pub struct World {
    /// The version of the game's place it was taken from.
    pub place_version: u32,
    pub frame: Frame,
    pub obstacles: Arc<Obstacles>,
    ground: Table,
    water: Option<Table>,
}

impl World {
    /// World x and z (studs) of the normalised map position (`u`, `v`).
    pub fn at(&self, u: f64, v: f64) -> (f64, f64) {
        (self.frame.x + u * self.frame.size, self.frame.z + v * self.frame.size)
    }

    /// The bare ground's height (m) at normalised map position (`u`, `v`): under water its bed.
    /// `None` where the map has no ground.
    pub fn ground_m(&self, u: f64, v: f64) -> Option<f64> {
        Some(self.ground.height(u * self.frame.size, v * self.frame.size)? * METRES_PER_STUD)
    }

    /// The water's surface (m) at normalised map position (`u`, `v`); `None` where it is dry.
    pub fn water_m(&self, u: f64, v: f64) -> Option<f64> {
        Some(self.water.as_ref()?.height(u * self.frame.size, v * self.frame.size)? * METRES_PER_STUD)
    }

    /// The highest ground anywhere on the map (m); infinitely low without ground.
    pub(crate) fn highest_ground_m(&self) -> f64 {
        self.ground.high * METRES_PER_STUD
    }

    pub fn has_water(&self) -> bool {
        self.water.is_some()
    }

    /// The mapped copy (for the memory report: how much of it is resident).
    pub fn mapped(&self) -> &[u8] {
        &self.ground.raw
    }

    /// Takes the pages read so far out of the working set (`Heightmap::release_pages`).
    pub fn release_pages(&self) {
        crate::release_pages(&self.ground.raw);
    }
}

/// Makes the cache hold the published `WORLD_FILE` of `map`, the map on screen: ahead of the
/// background downloads.
pub fn fetch_world(map: &MapInfo) -> Published {
    crate::published::fetch(&map.slug, WORLD_FILE, crate::Kind::World, true)
}

/// The map's ground, water and obstacles from the cache; `None` when it has none.
pub fn load_world(map: &MapInfo) -> io::Result<Option<World>> {
    let path = cache_dir().join(&map.slug).join(WORLD_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    read_world(&path).map(Some)
}

fn read_world(path: &Path) -> io::Result<World> {
    let bytes = std::fs::read(path)?;
    let sections = Sections::of(&bytes)?;
    let info: Info = serde_json::from_slice(&sections.unpack(b"INFO")?).map_err(io::Error::other)?;
    check_info(&info)?;
    let raw_path = path.with_file_name(WORLD_RAW_FILE);
    let sha = sha256_hex(&bytes);
    let (ground, water) = match open_raw(&raw_path, &sha).and_then(|raw| open_tables(&raw, &info).ok()) {
        Some(tables) => tables,
        None => {
            let raw = write_raw(&raw_path, &sha, &sections, &info)?;
            open_tables(&raw, &info)?
        }
    };
    let obstacles = obstacles(&sections.unpack(b"OBST")?, info.models)?;
    Ok(World { place_version: info.place_version, frame: info.frame, obstacles: Arc::new(obstacles), ground, water })
}

fn check_table_info(info: &TableInfo) -> io::Result<()> {
    if info.block == 0 || info.block > 4096 || info.across == 0 || info.down == 0 || !info.base.is_finite() || !info.unit.is_finite() || info.unit < 0.0 {
        return Err(damaged("invalid height table header"));
    }
    if info.across.checked_mul(info.down).is_none() {
        return Err(damaged("height table dimensions overflow"));
    }
    Ok(())
}

fn check_info(info: &Info) -> io::Result<()> {
    if !info.frame.x.is_finite() || !info.frame.z.is_finite() || !info.frame.size.is_finite() || info.frame.size <= 0.0 {
        return Err(damaged("invalid map frame"));
    }
    check_table_info(&info.ground)?;
    if let Some(water) = &info.water {
        check_table_info(water)?;
    }
    Ok(())
}

fn open_tables(raw: &Arc<Mmap>, info: &Info) -> io::Result<(Table, Option<Table>)> {
    let (ground, next) = table(raw, RAW_HEADER, &info.ground)?;
    let water = info.water.as_ref().map(|w| table(raw, next, w)).transpose()?.map(|(t, _)| t);
    Ok((ground, water))
}

fn damaged(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{WORLD_FILE}: {what}"))
}

/// The packed file's sections: tag, size unpacked, packed bytes.
struct Sections<'a>(Vec<([u8; 4], u32, &'a [u8])>);

impl<'a> Sections<'a> {
    fn of(bytes: &'a [u8]) -> io::Result<Self> {
        let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| damaged("cut short"));
        if bytes.get(..4) != Some(MAGIC) || word(4)? != VERSION {
            return Err(damaged("not a version this program reads"));
        }
        let count = word(8)? as usize;
        let mut at = count.checked_mul(16).and_then(|n| n.checked_add(12)).ok_or_else(|| damaged("cut short"))?;
        let mut sections = Vec::new();
        for k in 0..count {
            let entry = 12 + 16 * k;
            let (packing, size, packed) = (word(entry + 4)?, word(entry + 8)?, word(entry + 12)? as usize);
            let tag: [u8; 4] = bytes[entry..entry + 4].try_into().expect("four letters");
            let want_packing = u32::from(&tag == b"GRND" || &tag == b"WATR");
            if packing != want_packing {
                return Err(damaged("unknown section packing"));
            }
            let end = at.checked_add(packed).ok_or_else(|| damaged("cut short"))?;
            let body = bytes.get(at..end).ok_or_else(|| damaged("cut short"))?;
            if size > MAX_SECTION {
                return Err(damaged("a section too large"));
            }
            sections.push((tag, size, body));
            at = end;
        }
        Ok(Self(sections))
    }

    fn unpack(&self, tag: &[u8; 4]) -> io::Result<Vec<u8>> {
        let (_, size, packed) = self.0.iter().find(|s| &s.0 == tag).ok_or_else(|| damaged("a section missing"))?;
        let mut out = Vec::with_capacity(*size as usize);
        flate2::read::ZlibDecoder::new(*packed).take(u64::from(*size) + 1).read_to_end(&mut out)?;
        if out.len() != *size as usize {
            return Err(damaged("a section of another size than it says"));
        }
        Ok(out)
    }
}

/// `RAW_MAGIC` and the packed file's SHA-256 in hex, padded so that the tables begin on a page.
const RAW_HEADER: usize = 4096;

fn open_raw(path: &Path, sha: &str) -> Option<Arc<Mmap>> {
    let file = File::open(path).ok()?;
    // Safety: the copy is only ever written whole under another name and renamed into place.
    let raw = unsafe { Mmap::map(&file) }.ok()?;
    (raw.get(..8) == Some(RAW_MAGIC) && raw.get(8..72) == Some(sha.as_bytes())).then(|| Arc::new(raw))
}

fn write_raw(path: &Path, sha: &str, sections: &Sections, info: &Info) -> io::Result<Arc<Mmap>> {
    let mut out = vec![0u8; RAW_HEADER];
    out[..8].copy_from_slice(RAW_MAGIC);
    out[8..72].copy_from_slice(sha.as_bytes());
    unpack_table(&sections.unpack(b"GRND")?, &info.ground, &mut out)?;
    if let Some(water) = &info.water {
        unpack_table(&sections.unpack(b"WATR")?, water, &mut out)?;
    }
    let part = crate::part_path(path);
    let mut file = File::create(&part)?;
    file.write_all(&out)?;
    file.sync_all()?;
    drop(file);
    // An older copy mapped by another process cannot be replaced: the new one is used where it is.
    let at = match std::fs::rename(&part, path) {
        Ok(()) => path.to_path_buf(),
        Err(_) => part,
    };
    open_raw(&at, sha).ok_or_else(|| damaged("the unpacked copy could not be read back"))
}

/// Points a side of a block whose points are `step` studs apart.
fn side(info: &TableInfo, step: u8) -> io::Result<usize> {
    if step == 0 || info.block % u32::from(step) != 0 {
        return Err(damaged("a block with a step that does not divide it"));
    }
    Ok((info.block / u32::from(step)) as usize + 1)
}

/// A packed height table (the steps, then the low and the high bytes of what each value differs
/// from the one its neighbours foretell) as the raw copy has it, appended to `out`: the steps, the
/// position of each block's first value, the values.
fn unpack_table(packed: &[u8], info: &TableInfo, out: &mut Vec<u8>) -> io::Result<()> {
    let blocks = info.across as usize * info.down as usize;
    let steps = packed.get(..blocks).ok_or_else(|| damaged("a height table cut short"))?;
    let mut firsts = Vec::with_capacity(blocks);
    let mut count = 0usize;
    for &step in steps {
        firsts.push(count as u32);
        if step > 0 {
            count += side(info, step)?.pow(2);
        }
    }
    if packed.len() != blocks + 2 * count {
        return Err(damaged("a height table of another size than its blocks need"));
    }
    let (low, high) = packed[blocks..].split_at(count);
    out.extend_from_slice(steps);
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend(firsts.iter().flat_map(|f| f.to_le_bytes()));
    let mut values = vec![0u16; count];
    for (&step, &first) in steps.iter().zip(&firsts) {
        if step == 0 {
            continue;
        }
        let n = side(info, step)?;
        let first = first as usize;
        for k in 0..n * n {
            let folded = u16::from_le_bytes([low[first + k], high[first + k]]);
            let off = (folded >> 1) ^ (folded & 1).wrapping_neg();
            let at = |back: usize| values[first + k - back];
            let foretold = match (k % n > 0, k >= n) {
                (true, true) => at(1).wrapping_add(at(n)).wrapping_sub(at(n + 1)),
                (true, false) => at(1),
                (false, true) => at(n),
                (false, false) => 0,
            };
            values[first + k] = foretold.wrapping_add(off);
        }
    }
    out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    out.resize(out.len().next_multiple_of(4), 0);
    Ok(())
}

/// The height table at `start` of the raw copy, and where the next one begins.
fn table(raw: &Arc<Mmap>, start: usize, info: &TableInfo) -> io::Result<(Table, usize)> {
    let blocks = (info.across as usize).checked_mul(info.down as usize).ok_or_else(|| damaged("a height table too large"))?;
    let firsts = start.checked_add(blocks.next_multiple_of(4)).ok_or_else(|| damaged("the unpacked copy is cut short"))?;
    let values = blocks.checked_mul(4).and_then(|n| firsts.checked_add(n)).ok_or_else(|| damaged("the unpacked copy is cut short"))?;
    let mut table = Table { raw: raw.clone(), info: info.clone(), steps: start, firsts, values, high: f64::NEG_INFINITY };
    let steps = raw.get(start..start + table.blocks()).ok_or_else(|| damaged("the unpacked copy is cut short"))?;
    let first_bytes = raw.get(firsts..values).ok_or_else(|| damaged("the unpacked copy is cut short"))?;
    let mut count = 0usize;
    for (b, &step) in steps.iter().enumerate() {
        if step == 0 {
            continue;
        }
        let n = side(info, step)?;
        let cells = n.checked_mul(n).ok_or_else(|| damaged("a block too large"))?;
        let first = u32::from_le_bytes([first_bytes[4 * b], first_bytes[4 * b + 1], first_bytes[4 * b + 2], first_bytes[4 * b + 3]]) as usize;
        if first != count {
            return Err(damaged("the unpacked copy has a mismatched block index"));
        }
        count = count.checked_add(cells).ok_or_else(|| damaged("a height table too large"))?;
    }
    let end = count.checked_mul(2).and_then(|n| values.checked_add(n)).and_then(|n| n.checked_next_multiple_of(4)).ok_or_else(|| damaged("the unpacked copy is cut short"))?;
    if blocks == 0 || raw.len() < end {
        return Err(damaged("the unpacked copy is cut short"));
    }
    table.high = (0..count).filter_map(|k| table.value(k)).fold(f64::NEG_INFINITY, f64::max);
    Ok((table, end))
}

/// The obstacle section's columns in turn.
struct Columns<'a>(&'a [u8]);

impl<'a> Columns<'a> {
    fn take(&mut self, bytes: usize) -> io::Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(bytes).ok_or_else(|| damaged("the obstacles are cut short"))?;
        self.0 = rest;
        Ok(head)
    }

    fn of<const N: usize, T>(&mut self, count: usize, read: impl Fn([u8; N]) -> T) -> io::Result<Vec<T>> {
        let bytes = count.checked_mul(N).ok_or_else(|| damaged("the obstacles are cut short"))?;
        Ok(self.take(bytes)?.as_chunks::<N>().0.iter().map(|&b| read(b)).collect())
    }

    fn vectors(&mut self, count: usize) -> io::Result<Vec<[f32; 3]>> {
        self.of::<12, _>(count, |b| [0, 4, 8].map(|k| f32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]])))
    }
}

fn obstacles(bytes: &[u8], models: Vec<Model>) -> io::Result<Obstacles> {
    let mut columns = Columns(bytes);
    let counts = columns.of::<4, _>(4, u32::from_le_bytes)?;
    let [shapes, boxes, objects, parts] = [counts[0], counts[1], counts[2], counts[3]].map(|n| n as usize);
    let sizes = columns.vectors(shapes)?;
    let cells = columns.of::<3, _>(shapes, |c| c)?;
    let firsts = columns.of::<4, _>(shapes, u32::from_le_bytes)?;
    let numbers = columns.of::<4, _>(shapes, u32::from_le_bytes)?;
    let corners = columns.of::<6, _>(boxes, |b| b)?;
    let shapes = (0..shapes)
        .map(|s| {
            if !sizes[s].iter().all(|v| v.is_finite() && *v >= 0.0) {
                return Err(damaged("a shape of invalid size"));
            }
            let end = (firsts[s] as usize).checked_add(numbers[s] as usize).ok_or_else(|| damaged("a shape without its boxes"))?;
            let own = corners.get(firsts[s] as usize..end).ok_or_else(|| damaged("a shape without its boxes"))?;
            let corner = |cell: &[u8], axis: usize| sizes[s][axis] * (f32::from(cell[axis]) / f32::from(cells[s][axis].max(1)) - 0.5);
            Ok(Shape { boxes: own.iter().map(|b| [[0, 1, 2].map(|a| corner(&b[..3], a)), [0, 1, 2].map(|a| corner(&b[3..], a))]).collect() })
        })
        .collect::<io::Result<Vec<Shape>>>()?;
    let objects = columns.of::<2, _>(objects, u16::from_le_bytes)?;
    if objects.iter().any(|&m| usize::from(m) >= models.len()) {
        return Err(damaged("an object of no model"));
    }
    let of = columns.of::<4, _>(parts, u32::from_le_bytes)?;
    let forms = columns.of::<2, _>(parts, u16::from_le_bytes)?;
    let centres = columns.vectors(parts)?;
    let turns = columns.of::<8, _>(parts, |b| [0, 2, 4, 6].map(|k| f32::from(i16::from_le_bytes([b[k], b[k + 1]])) / 32767.0))?;
    let sizes = columns.vectors(parts)?;
    let parts = (0..parts)
        .map(|p| {
            let form = match forms[p] {
                0xFFFF => Form::Box,
                0xFFFE => Form::Wedge,
                s if usize::from(s) < shapes.len() => Form::Shape(s),
                _ => return Err(damaged("a part of no shape")),
            };
            if of[p] as usize >= objects.len() {
                return Err(damaged("a part of no object"));
            }
            if !centres[p].iter().all(|v| v.is_finite()) || !sizes[p].iter().all(|v| v.is_finite() && *v >= 0.0) {
                return Err(damaged("a part of invalid geometry"));
            }
            Ok(Part { object: of[p], form, centre: centres[p], rotation: rotation(turns[p]), half: sizes[p].map(|s| s / 2.0) })
        })
        .collect::<io::Result<Vec<Part>>>()?;
    Ok(Obstacles::new(models, objects, shapes, parts))
}

/// The rotation matrix, row by row, of a quaternion (x, y, z, w).
fn rotation(q: [f32; 4]) -> [[f32; 3]; 3] {
    let n = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(f32::MIN_POSITIVE);
    let [x, y, z, w] = q.map(|v| v / n);
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// A made-up map of `tools/data-host/test_world.py` ("small" or "flat"), for the tests of what is
/// done with a map; `name` is the test's own.
#[cfg(test)]
pub(crate) fn made_up(map: &str, name: &str) -> World {
    let path = tests::copied(map, name);
    let world = read_world(&path).expect("the made-up map");
    // Mapped, so the copy stays readable after its name is gone.
    let _ = std::fs::remove_dir_all(path.parent().expect("a folder"));
    world
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// A copy of the made-up map "small" in a folder of its own, and what it must say.
    fn small(name: &str) -> (std::path::PathBuf, Value) {
        (copied("small", name), serde_json::from_slice(&std::fs::read(fixtures().join("small.json")).unwrap()).unwrap())
    }

    fn fixtures() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/world")
    }

    pub(super) fn copied(map: &str, name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("mtc-world-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(fixtures().join(format!("{map}.bin")), folder.join(WORLD_FILE)).unwrap();
        folder.join(WORLD_FILE)
    }

    fn numbers(v: &Value) -> Vec<f64> {
        v.as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect()
    }

    #[test]
    fn ground_and_water_are_where_they_were_put() {
        let (path, expected) = small("heights");
        let world = read_world(&path).unwrap();
        assert_eq!(world.place_version, 7);
        assert_eq!(numbers(&expected["frame"]), [world.frame.x, world.frame.z, world.frame.size]);
        let (mut compared, mut wet) = (0, 0);
        for p in expected["points"].as_array().unwrap() {
            let (x, z) = (p["x"].as_f64().unwrap(), p["z"].as_f64().unwrap());
            let (u, v) = (x / world.frame.size, z / world.frame.size);
            let ground = world.ground_m(u, v).map(|m| m / METRES_PER_STUD);
            // The hole is in the corner; its rim lies between two points.
            let rim = x < 75.0 && z < 45.0 && (x > 65.0 || z > 35.0);
            match p["ground"].as_f64() {
                _ if rim => {}
                None => assert_eq!(ground, None, "a hole at {x}, {z}"),
                Some(h) => {
                    let rough = (60.0..132.0).contains(&x) && (60.0..132.0).contains(&z);
                    let off = (ground.expect("ground") - h).abs();
                    assert!(off < if rough { 0.9 } else { 0.1 }, "{off} studs off at {x}, {z}");
                    compared += 1;
                }
            }
            match &p["water"] {
                Value::Null => assert_eq!(world.water_m(u, v), None, "dry at {x}, {z}"),
                Value::Number(h) => {
                    assert!((world.water_m(u, v).expect("water") / METRES_PER_STUD - h.as_f64().unwrap()).abs() < 0.006, "the surface at {x}, {z}");
                    assert!(ground.expect("a bed") < h.as_f64().unwrap());
                    wet += 1;
                }
                _ => {}
            }
        }
        assert!(compared > 30 && wet >= 1, "{compared} heights, {wet} under water");
        // Beyond the map its edge stands in.
        assert_eq!(world.ground_m(1.2, 0.5), world.ground_m(1.2 + 1.0, 0.5));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn obstacles_keep_their_place_shape_and_kind() {
        let (path, expected) = small("obstacles");
        let obstacles = read_world(&path).unwrap().obstacles;
        let parts = expected["parts"].as_array().unwrap();
        assert_eq!(obstacles.parts.len(), parts.len());
        for (part, p) in obstacles.parts.iter().zip(parts) {
            assert_eq!(u64::from(part.object), p["object"].as_u64().unwrap());
            assert_eq!(part.form, match p["form"].as_str().unwrap() {
                "box" => Form::Box,
                "wedge" => Form::Wedge,
                _ => Form::Shape(0),
            });
            for a in 0..3 {
                assert!((f64::from(part.centre[a]) - numbers(&p["centre"])[a]).abs() < 1e-3);
                assert!((f64::from(part.half[a]) * 2.0 - numbers(&p["size"])[a]).abs() < 1e-3);
                for b in 0..3 {
                    assert!((f64::from(part.rotation[a][b]) - numbers(&p["rotation"])[3 * a + b]).abs() < 2e-4, "{part:?}");
                }
            }
        }
        for (b, e) in obstacles.shapes[0].boxes.iter().zip(expected["shape"].as_array().unwrap()) {
            assert_eq!([b[0].map(f64::from).to_vec(), b[1].map(f64::from).to_vec()], [numbers(&e[0]), numbers(&e[1])]);
        }
        let kinds: Vec<_> = obstacles.parts.iter().map(|p| (obstacles.model(p).kind, obstacles.model(p).destructible)).collect();
        use ThingKind::{Fence, House, Other, Tree};
        assert_eq!(kinds, [(House, false), (House, false), (Other, false), (Tree, true), (Fence, true), (Other, false)]);
        assert_eq!(obstacles.model(&obstacles.parts[3]).look.as_deref(), Some("pine"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_unpacked_copy_belongs_to_one_file() {
        let (path, _) = small("raw");
        let first = read_world(&path).unwrap();
        let raw = path.with_file_name(WORLD_RAW_FILE);
        let written = std::fs::metadata(&raw).unwrap().modified().unwrap();
        let again = read_world(&path).unwrap();
        assert_eq!(std::fs::metadata(&raw).unwrap().modified().unwrap(), written, "used as it is");
        assert_eq!(first.ground_m(0.4, 0.6), again.ground_m(0.4, 0.6));
        drop((first, again));
        // A copy of another file is made anew.
        let mut other = std::fs::read(&raw).unwrap();
        other[8] ^= 1;
        std::fs::write(&raw, other).unwrap();
        read_world(&path).unwrap();
        assert_eq!(&std::fs::read(&raw).unwrap()[8..72], sha256_hex(&std::fs::read(&path).unwrap()).as_bytes());
        // A file cut short or of a later version is refused.
        let bytes = std::fs::read(&path).unwrap();
        for k in [3, 11, 40, bytes.len() / 2, bytes.len() - 1] {
            std::fs::write(&path, &bytes[..k]).unwrap();
            assert!(read_world(&path).is_err(), "{k} bytes");
        }
        let mut later = bytes.clone();
        later[4] = 2;
        std::fs::write(&path, later).unwrap();
        assert!(read_world(&path).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
