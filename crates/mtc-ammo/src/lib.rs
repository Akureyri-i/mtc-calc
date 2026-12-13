//! Ammunition data from the MTC data service (`shells.json`) and the
//! matching of what the loading UI shows against it.
//!
//! - Weapon: the label ("155 mm M284", "227mm M269") names calibre and model; the data names
//!   them "155mm M284". Matched on the calibre's whole number and the model.
//! - Shell: a card shows a name prefix (often cut, "M107 High..."), the muzzle velocity at the
//!   selected charge and whether it has charges. Candidates are the weapon's shells starting with
//!   the prefix, with that velocity, and with the selected charge in their name ("High Charge") —
//!   or, for a card without charges, without one. Shells left over that fly alike (HE, VT and PF
//!   fuzes) are one ballistic choice.
//!
//! A shell's physics convert to the ballistics model's `Projectile` as the upstream calculator's
//! `fetchGuns.ts` does (explosive mass rounded to 4 decimals, zero drag left out).
//!
//! Text from the screen is read imperfectly: look-alike glyphs (5/S, 1/I, 0/O, 8/B, 2/Z) count as
//! equal, unread glyphs (`?`) count as errors, and names are matched by edit distance: the closest
//! candidates win, within about one error per four glyphs (`MAX_ERROR_SHARE`).

use std::collections::BTreeMap;

pub mod fetch;

use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeLevel {
    Low,
    Medium,
    High,
}

impl ChargeLevel {
    pub const ALL: [ChargeLevel; 3] = [Self::Low, Self::Medium, Self::High];

    pub fn word(self) -> &'static str {
        match self {
            Self::Low => "Low Charge",
            Self::Medium => "Medium Charge",
            Self::High => "High Charge",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Ballistics {
    pub gravity: f64,
    pub lifetime: f64,
    #[serde(rename = "dragConstant", default)]
    pub drag: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Explosive {
    /// kg.
    pub mass: f64,
    /// Blast reach (m): the explosion damages within it. The upstream calculator draws it in
    /// metres, and its formula from `mass` gives the same value (M107: 49.7 m).
    #[serde(default)]
    pub radius: f64,
    /// Within this (m) the blast kills.
    #[serde(rename = "killRadius", default)]
    pub kill_radius: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cluster {
    pub submunitions: f64,
    #[serde(default)]
    pub deploy_factor: f64,
    /// Full spread angle, degrees.
    #[serde(default)]
    pub dispersion: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Shell {
    pub name: String,
    /// Muzzle velocity, m/s.
    pub velocity: f64,
    #[serde(rename = "type", default)]
    pub kind: String,
    pub ballistics: Ballistics,
    #[serde(default)]
    pub explosive: Option<Explosive>,
    #[serde(default)]
    pub cluster: Option<Cluster>,
    /// Spread of a rocket (or an automatic grenade launcher's grenade); howitzer and mortar
    /// shells have none. A weapon with it loads a whole pod or belt at once and, emptied, needs
    /// resupply.
    #[serde(default)]
    pub dispersion: Option<f64>,
}

impl Shell {
    /// Fired in salvos from a pod loaded at once (rockets): emptied, the weapon needs resupply,
    /// not another loading.
    pub fn salvo(&self) -> bool {
        self.dispersion.is_some_and(|d| d > 0.0)
    }

    /// The charge named in the shell's name, if any.
    pub fn charge(&self) -> Option<ChargeLevel> {
        ChargeLevel::ALL.into_iter().find(|c| self.name.contains(c.word()))
    }

    /// The name without its charge ("M107 High Charge VT" → "M107 VT").
    pub fn base_name(&self) -> String {
        match self.charge() {
            Some(c) => self.name.replacen(c.word(), "", 1).split_whitespace().collect::<Vec<_>>().join(" "),
            None => self.name.clone(),
        }
    }

    /// The physics for the ballistics model, as the upstream calculator builds it.
    pub fn projectile(&self) -> mtc_ballistics::Projectile {
        let nonzero = |v: f64| (v != 0.0).then_some(v);
        mtc_ballistics::Projectile {
            velocity: self.velocity,
            gravity: Some(self.ballistics.gravity),
            drag_constant: nonzero(self.ballistics.drag),
            lifetime: Some(self.ballistics.lifetime),
            submunitions: self.cluster.as_ref().map(|c| c.submunitions),
            submunition_angular_dispersion: self.cluster.as_ref().and_then(|c| nonzero(c.dispersion)),
            submunition_deploy_factor: self.cluster.as_ref().and_then(|c| nonzero(c.deploy_factor)),
            explosive_mass: self.explosive.as_ref().map(|e| (e.mass * 1e4).round() / 1e4),
        }
    }
}

#[derive(Deserialize)]
struct File {
    data: BTreeMap<String, Game>,
}

#[derive(Deserialize)]
struct Game {
    data: BTreeMap<String, Vec<Shell>>,
}

pub struct AmmoData {
    /// Weapon data name ("155mm M284") to its shells.
    weapons: BTreeMap<String, Vec<Shell>>,
}

/// Look-alike glyphs read from the screen.
fn glyph_class(c: char) -> char {
    match c {
        '5' | 'S' | 's' => 'S',
        '1' | 'I' | 'l' | 'i' | '|' => 'I',
        '0' | 'O' | 'o' => 'O',
        '8' | 'B' => 'B',
        '2' | 'Z' | 'z' => 'Z',
        c => c,
    }
}

/// Errors allowed per glyph of the text read.
const MAX_ERROR_SHARE: f64 = 0.25;

fn same_glyph(a: char, b: char) -> bool {
    a != '?' && b != '?' && glyph_class(a) == glyph_class(b)
}

/// Edit distance between `read` and the start of `name` (spaces ignored on both sides: a narrow
/// space can go unread): the fewest edits turning `read` into some prefix of `name`.
fn prefix_distance(name: &str, read: &str) -> usize {
    let n: Vec<char> = name.chars().filter(|c| *c != ' ').collect();
    let r: Vec<char> = read.chars().filter(|c| *c != ' ').collect();
    // d[j]: distance between the glyphs read so far and n[..j].
    let mut d: Vec<usize> = (0..=n.len()).collect();
    for (i, &rc) in r.iter().enumerate() {
        let mut next = vec![i + 1; n.len() + 1];
        for j in 1..=n.len() {
            let sub = d[j - 1] + usize::from(!same_glyph(rc, n[j - 1]));
            next[j] = sub.min(d[j] + 1).min(next[j - 1] + 1);
        }
        d = next;
    }
    d.into_iter().min().unwrap_or(0)
}

/// Edit distance between the glyphs read and the whole of `name` (spaces ignored, look-alike
/// glyphs equal), as `prefix_distance` without stopping early.
fn whole_distance(name: &str, read: &str) -> usize {
    let n: Vec<char> = name.chars().filter(|c| *c != ' ').collect();
    let r: Vec<char> = read.chars().filter(|c| *c != ' ').collect();
    let mut d: Vec<usize> = (0..=n.len()).collect();
    for (i, &rc) in r.iter().enumerate() {
        let mut next = vec![i + 1; n.len() + 1];
        for j in 1..=n.len() {
            let sub = d[j - 1] + usize::from(!same_glyph(rc, n[j - 1]));
            next[j] = sub.min(d[j] + 1).min(next[j - 1] + 1);
        }
        d = next;
    }
    d[n.len()]
}

/// A shell's name with a trailing charge dropped ("M107 High Charge" → "M107"), as some cards
/// show it.
fn shown_name(shell: &Shell) -> String {
    ChargeLevel::ALL
        .into_iter()
        .find_map(|c| shell.name.strip_suffix(c.word()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| shell.name.clone(), str::to_owned)
}

fn allowed_errors(read: &str) -> usize {
    ((read.chars().filter(|c| *c != ' ').count() as f64) * MAX_ERROR_SHARE).ceil() as usize
}

/// Look-alike letters read as digits.
fn as_digits(text: &str) -> String {
    text.chars()
        .map(|c| match glyph_class(c) {
            'S' => '5',
            'I' => '1',
            'O' => '0',
            'B' => '8',
            'Z' => '2',
            c => c,
        })
        .collect()
}

/// The weapon display name shown in the game's weapon box for a shell-data weapon name
/// (`data/weapon_display_names.json`).
pub fn display_name(weapon: &str) -> Option<&'static str> {
    static NAMES: std::sync::OnceLock<BTreeMap<String, String>> = std::sync::OnceLock::new();
    let map = NAMES.get_or_init(|| {
        serde_json::from_str(include_str!("../../../data/weapon_display_names.json")).expect("data/weapon_display_names.json")
    });
    map.get(weapon).map(String::as_str)
}

/// Lowercase letters the "mm" between a label's calibre and its model is misread as at some sizes
/// (such as "152.4 roon2A64", "155 rnnhL62", "203itnm 2A44").
const UNIT_LOOKALIKES: &str = "mnrohit";

/// A label with its unit misread (`UNIT_LOOKALIKES`, two to four of them, between a calibre with a
/// digit in it and a model starting with a digit or a capital) written with " mm " there; any other
/// text as it is.
fn mend_unit(text: &str) -> std::borrow::Cow<'_, str> {
    let t = text.trim_start();
    let calibre_len = t.find(|c: char| !(c.is_ascii_digit() || ".ODIl|SBZ".contains(c))).unwrap_or(t.len());
    let (calibre, rest) = t.split_at(calibre_len);
    let rest = rest.trim_start();
    let unit_len = rest.find(|c: char| !UNIT_LOOKALIKES.contains(c)).unwrap_or(rest.len());
    let (unit, model) = rest.split_at(unit_len);
    let model = model.trim_start();
    let mended = calibre.chars().any(|c| c.is_ascii_digit())
        && (2..=4).contains(&unit.chars().count())
        && model.chars().next().is_some_and(|c| c.is_ascii_digit() || c.is_ascii_uppercase());
    if mended { std::borrow::Cow::Owned(format!("{calibre} mm {model}")) } else { std::borrow::Cow::Borrowed(text) }
}

/// The model a label ends with, without unit letters stuck to its front ("mm2A46M-1"), when it is
/// at least three glyphs long.
fn model_token(label: &str) -> Option<String> {
    let last = mend_unit(label).split_whitespace().last()?.to_owned();
    let start = last.find(|c: char| !UNIT_LOOKALIKES.contains(c)).unwrap_or(last.len());
    let model = &last[start..];
    (model.chars().count() >= 3 && model.chars().next().is_some_and(|c| c.is_ascii_digit() || c.is_ascii_uppercase())).then(|| model.to_owned())
}

fn valid_model(model: &str) -> bool {
    let unknowns = model.chars().filter(|&c| c == '?').count();
    let total = model.chars().count();
    unknowns == 0 || (total - unknowns >= 2 && unknowns * 2 < total)
}

fn calibre_and_model(text: &str) -> Option<(u32, String)> {
    let text = &*mend_unit(text);
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if let [model, calibre] = tokens.as_slice()
        && let Some(digits) = calibre.strip_suffix("mm")
        && !model.ends_with("mm")
        && valid_model(model)
        && let Ok(c) = as_digits(digits).split('.').next().unwrap_or("").parse::<u32>()
    {
        return Some((c, (*model).to_owned()));
    }
    let calibre: String = as_digits(text).trim_start().chars().take_while(char::is_ascii_digit).collect();
    let model = tokens.last()?.to_string();
    // The game cuts a label that does not fit its box with "...": cut right after the calibre
    // ("152.4 mm...") it names the calibre and no model.
    if tokens.len() >= 2
        && !calibre.is_empty()
        && let Some(cut) = model.strip_suffix("...").or_else(|| model.strip_suffix('…'))
        && cut.trim_end_matches('.').ends_with("mm")
    {
        return Some((calibre.parse().ok()?, String::new()));
    }
    // The model is the token after "mm" ("227mm M269" has none between).
    if model.ends_with("mm") || calibre.is_empty() || !valid_model(&model) {
        return None;
    }
    Some((calibre.parse().ok()?, model))
}

/// Whether two weapon labels as read name the same weapon: the same calibre and models within the
/// read tolerance (a misread letter is still the same label); labels without a calibre and model
/// only when equal.
pub fn same_weapon_label(a: &str, b: &str) -> bool {
    match (calibre_and_model(a), calibre_and_model(b)) {
        (Some((ca, ma)), Some((cb, mb))) => {
            ca == cb && whole_distance(&ma, &mb) <= allowed_errors(&ma).max(allowed_errors(&mb))
        }
        _ => a.trim() == b.trim(),
    }
}

/// Whether two labels show the same calibre ("220 mm T6" and "220 mm TOS-1A").
pub fn same_calibre(a: &str, b: &str) -> bool {
    matches!((calibre_and_model(a), calibre_and_model(b)), (Some((ca, _)), Some((cb, _))) if ca == cb)
}

/// Whether the label `read` is `current` cut off: the same calibre and a model that is the start of
/// `current`'s and shorter (for example "152.4 mm 2" while the loading label animates). Such a read
/// is not another weapon.
pub fn cut_off_label(read: &str, current: &str) -> bool {
    match (calibre_and_model(read), calibre_and_model(current)) {
        (Some((cr, mr)), Some((cc, mc))) => cr == cc && mr.chars().count() < mc.chars().count() && mc.starts_with(&mr),
        _ => false,
    }
}

/// The artillery weapons: every weapon the wiki's vehicle and placeable data flag `artillery` (the
/// flag the original calculator selects by, `fetchGuns.ts`), with the elevation range of the
/// turrets that carry it. Built from the wiki data downloaded at run time (`fetch`), else the copy
/// compiled in (`data/artillery_weapons.json`, built the same way).
#[derive(Clone, Debug, PartialEq, Deserialize, serde::Serialize)]
pub struct WeaponTable {
    pub weapons: Vec<ArtilleryWeapon>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, serde::Serialize)]
pub struct ArtilleryWeapon {
    pub name: String,
    /// The turrets' vertical traverse (degrees, relative to the hull; the widest over all mounts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_elevation: Option<(f64, f64)>,
    /// The turrets' traverse speeds (degrees a second, horizontal and vertical; the fastest over
    /// all mounts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_speed: Option<(f64, f64)>,
    /// The vehicles and placeables that carry it (the wiki's entity names), for picking a gun by
    /// hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vehicles: Vec<String>,
}

static WEAPON_TABLE: std::sync::OnceLock<WeaponTable> = std::sync::OnceLock::new();

impl WeaponTable {
    /// The table compiled into the program.
    pub fn compiled() -> Self {
        serde_json::from_str(include_str!("../../../data/artillery_weapons.json")).expect("data/artillery_weapons.json")
    }

    /// The table from the wiki's `vehicles.json` and `placeables.json` (towed guns, mortars):
    /// every `Weapon` module with a name, flagged artillery
    /// in any entity (the D-30 is flagged in one and not another), with the min and max of the
    /// vertical traverse of every `Turret` module that lists it.
    pub fn from_wiki(sources: &[&str]) -> Result<Self, String> {
        use serde_json::Value;
        // Every module table with the entity it belongs to: the key the entity stands under (its
        // alterations' tables count as the entity's).
        type Table<'a> = (Option<&'a str>, &'a serde_json::Map<String, Value>);
        fn modules<'a>(node: &'a Value, owner: Option<&'a str>, out: &mut Vec<Table<'a>>) {
            match node {
                Value::Object(map) => {
                    let entity = matches!(map.get("modules"), Some(Value::Object(_)));
                    if let Some(Value::Object(m)) = map.get("modules") {
                        out.push((owner, m));
                    }
                    map.iter().for_each(|(k, v)| modules(v, if entity { owner } else { Some(k.as_str()) }, out));
                }
                Value::Array(list) => list.iter().for_each(|v| modules(v, owner, out)),
                _ => {}
            }
        }
        // Python's truth, as the tool reads the flag.
        fn truthy(v: Option<&Value>) -> bool {
            match v {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(Value::Number(n)) => n.as_f64() != Some(0.0),
                Some(Value::String(s)) => !s.is_empty(),
                Some(Value::Array(a)) => !a.is_empty(),
                Some(Value::Object(o)) => !o.is_empty(),
            }
        }
        fn weapon_name(module: &Value) -> Option<String> {
            (module.get("type")?.as_str()? == "Weapon").then_some(())?;
            Some(module.get("data")?.get("name")?.as_str()?.to_string()).filter(|n| !n.is_empty())
        }
        let mut flagged = BTreeMap::<String, bool>::new();
        let mut limits = BTreeMap::<String, (f64, f64)>::new();
        let mut speeds = BTreeMap::<String, (f64, f64)>::new();
        let mut carriers = BTreeMap::<String, std::collections::BTreeSet<String>>::new();
        for source in sources {
            let root: Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
            let mut found = Vec::new();
            modules(&root, None, &mut found);
            for (owner, table) in found {
                for module in table.values() {
                    if let Some(name) = weapon_name(module) {
                        *flagged.entry(name.clone()).or_default() |= truthy(module["data"].get("artillery"));
                        if let Some(owner) = owner {
                            carriers.entry(name).or_default().insert(owner.to_owned());
                        }
                    }
                }
                for module in table.values() {
                    if module.get("type").and_then(Value::as_str) != Some("Turret") {
                        continue;
                    }
                    let vertical = &module["data"]["traverse"]["vertical"];
                    let speed = &module["data"]["traverse"]["speed"];
                    let range = vertical["min"].as_f64().zip(vertical["max"].as_f64());
                    let rate = speed["horizontal"].as_f64().zip(speed["vertical"].as_f64());
                    for weapon in module["data"]["weapons"].as_array().into_iter().flatten() {
                        let Some(name) = weapon.as_str().and_then(|r| table.get(r)).and_then(weapon_name) else { continue };
                        if let Some((lo, hi)) = range {
                            let r = limits.entry(name.clone()).or_insert((lo, hi));
                            *r = (r.0.min(lo), r.1.max(hi));
                        }
                        if let Some((h, v)) = rate {
                            let r = speeds.entry(name).or_insert((h, v));
                            *r = (r.0.max(h), r.1.max(v));
                        }
                    }
                }
            }
        }
        let weapons: Vec<ArtilleryWeapon> = flagged
            .into_iter()
            .filter(|(_, artillery)| *artillery)
            .map(|(name, _)| ArtilleryWeapon {
                wiki_elevation: limits.get(&name).copied(),
                wiki_speed: speeds.get(&name).copied(),
                vehicles: carriers.get(&name).map(|v| v.iter().cloned().collect()).unwrap_or_default(),
                name,
            })
            .collect();
        if weapons.is_empty() {
            return Err("no weapon flagged artillery".into());
        }
        Ok(Self { weapons })
    }

    /// Makes this the table the program goes by. Done once at start, before anything asks; `false`
    /// when the compiled one was already in use.
    pub fn install(self) -> bool {
        WEAPON_TABLE.set(self).is_ok()
    }

    /// The table in use: the installed one, else the compiled one.
    pub fn current() -> &'static WeaponTable {
        WEAPON_TABLE.get_or_init(Self::compiled)
    }
}

/// How fast the weapon's turret turns (degrees a second, horizontal and vertical), when the wiki
/// says.
pub fn traverse_speed(weapon: &str) -> Option<(f64, f64)> {
    WeaponTable::current().weapons.iter().find(|w| w.name == weapon).and_then(|w| w.wiki_speed)
}

/// The vehicles and placeables that carry an artillery weapon (none known: empty).
pub fn carriers(weapon: &str) -> &'static [String] {
    WeaponTable::current().weapons.iter().find(|w| w.name == weapon).map_or(&[], |w| w.vehicles.as_slice())
}

/// The calibre (mm) a weapon name or label names ("155mm M185", "L9A1 165mm").
pub fn calibre(name: &str) -> Option<u32> {
    calibre_and_model(name).map(|(c, _)| c)
}

/// Whether `weapon` (the data's name, as decided from the label and the cards) is an artillery
/// weapon (`WeaponTable`). Tank guns share the game's loading menu and are in the shell data too,
/// but get no HUD. An exact name: a misread label never decides it (one read as `?,9c? mm M3` once
/// passed a looser match).
pub fn is_artillery_weapon(weapon: &str) -> bool {
    WeaponTable::current().weapons.iter().any(|w| w.name == weapon)
}

/// Mortars whose wiki range counts from a resting angle, not from level (`60mm M2`: wiki −12.5..32.5,
/// readout 40..85): only a range checked against the readout serves for them.
const RELATIVE_RANGE: [&str; 3] = ["60mm M2", "120mm M120", "60 mm Soltam Mortar"];

/// The elevation range of `weapon` in degrees, as the game's readout shows it on flat ground.
/// `weapon` is the data's name as decided from the label and the cards (a converted 2S19's
/// `152mm 2A64M` shows the same label as `152mm 2A64`, in the same turret). The range comes from
/// `data/elevation_limits.json` (checked against the readout), else the wiki's turret range
/// (`WeaponTable`); the four guns checked read exactly the wiki's range (M284, 2A64, L62, D-30).
/// Launchers whose boxes meet the hull at some headings (M270, BM-21) and the 2S7 have no single
/// range to measure; for them the HUD goes by the wiki's maximum, the most the gun can reach.
pub fn elevation_limits(weapon: &str) -> Option<(f64, f64)> {
    static LIMITS: std::sync::OnceLock<Vec<(String, (f64, f64))>> = std::sync::OnceLock::new();
    #[derive(Deserialize)]
    struct Entry {
        name: String,
        elevation: (f64, f64),
    }
    #[derive(Deserialize)]
    struct List {
        weapons: Vec<Entry>,
    }
    let limits = LIMITS.get_or_init(|| {
        serde_json::from_str::<List>(include_str!("../../../data/elevation_limits.json")).expect("data/elevation_limits.json").weapons.into_iter().map(|e| (e.name, e.elevation)).collect()
    });
    if let Some((_, range)) = limits.iter().find(|(name, _)| name == weapon) {
        return Some(*range);
    }
    WeaponTable::current().weapons.iter().filter(|w| !RELATIVE_RANGE.contains(&w.name.as_str())).find(|w| w.name == weapon).and_then(|w| w.wiki_elevation)
}


/// A crew seat besides the gunner's that the player's arrow may be read from.
#[derive(Clone, Copy, Debug, Deserialize, Hash, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CrewSeat {
    Loader,
    Commander,
    Driver,
    BowGunner,
}

impl CrewSeat {
    /// Whether the arrow's jump from the gunner's seat to this one has been verified on screen to
    /// match the calibrated seat offset. Other seats' offsets are logged but not applied.
    pub fn offset_checked(self) -> bool {
        self == CrewSeat::Loader
    }
}

#[derive(Deserialize)]
struct LaunchEntry {
    #[serde(default)]
    weapon: String,
    #[serde(default)]
    mounted: Option<bool>,
    height_m: f64,
    ahead_m: f64,
    #[serde(default)]
    right_m: f64,
    #[serde(default)]
    arm_m: f64,
    #[serde(default)]
    arm_deg: f64,
    /// Where other seats sit from the gunner's, forward along the bore and right of it (m), for
    /// the seats that keep their place against the gun.
    #[serde(default)]
    seats: std::collections::HashMap<CrewSeat, (f64, f64)>,
}

#[derive(Deserialize)]
struct LaunchTable {
    points: Vec<LaunchEntry>,
    like: std::collections::HashMap<String, String>,
    default: LaunchEntry,
}

impl LaunchTable {
    fn current() -> &'static Self {
        static TABLE: std::sync::OnceLock<LaunchTable> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| serde_json::from_str(include_str!("../../../data/launch_points.json")).expect("data/launch_points.json"))
    }

    /// `weapon`'s own entry for a gunner on a vehicle icon (`mounted`) or on foot.
    fn own(&self, weapon: &str, mounted: Option<bool>) -> Option<&LaunchEntry> {
        let own = || self.points.iter().filter(|e| e.weapon == weapon);
        mounted.and_then(|m| own().find(|e| e.mounted == Some(m))).or_else(|| own().next())
    }
}

/// Where `weapon`'s shell leaves the gun relative to the player's arrow in the gunner's seat
/// (`data/launch_points.json`), and the weapon it was taken from when it has no entry of its own
/// (`None`: its own).
pub fn launch_point(weapon: &str) -> (mtc_ballistics::LaunchPoint, Option<&'static str>) {
    launch_point_for(weapon, None)
}

/// `launch_point` for a gunner whose arrow is on a vehicle icon (`mounted`) or on foot, as on an
/// emplaced gun: weapons carried both ways have an entry for each.
pub fn launch_point_for(weapon: &str, mounted: Option<bool>) -> (mtc_ballistics::LaunchPoint, Option<&'static str>) {
    let table = LaunchTable::current();
    let point = |e: &LaunchEntry| mtc_ballistics::LaunchPoint { height_m: e.height_m, ahead_m: e.ahead_m, right_m: e.right_m, arm_m: e.arm_m, arm_deg: e.arm_deg };
    if let Some(e) = table.own(weapon, mounted) {
        return (point(e), None);
    }
    match table.like.get(weapon) {
        Some(from) => (point(table.own(from, mounted).expect("launch_points.json: like names a weapon with an entry")), Some(from.as_str())),
        None => (point(&table.default), Some("default")),
    }
}

/// Where `seat` sits from the gunner's in `weapon`'s vehicle, when it keeps its place against the
/// gun (it turns with it, or the gun does not turn): m forward along the bore and right of it.
pub fn seat_offset(weapon: &str, mounted: Option<bool>, seat: CrewSeat) -> Option<(f64, f64)> {
    LaunchTable::current().own(weapon, mounted)?.seats.get(&seat).copied()
}

/// The values `data/shell_patches.json` has for shells whose data lacks them.
fn patch(weapons: &mut BTreeMap<String, Vec<Shell>>) {
    #[derive(Deserialize)]
    struct Patches {
        clusters: Vec<ClusterPatch>,
    }
    #[derive(Deserialize)]
    struct ClusterPatch {
        weapon: String,
        shell: String,
        cluster: Cluster,
    }
    let patches: Patches = serde_json::from_str(include_str!("../../../data/shell_patches.json")).expect("data/shell_patches.json");
    for p in patches.clusters {
        for shell in weapons.get_mut(&p.weapon).into_iter().flatten().filter(|s| s.name == p.shell && s.cluster.is_none()) {
            shell.cluster = Some(p.cluster.clone());
        }
    }
}

/// The muzzle velocity in a card's value text ("684 m/s", digits possibly read as look-alikes).
pub fn velocity_in(text: &str) -> Option<u32> {
    let digits: String = as_digits(text).trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

impl AmmoData {
    /// Parses the data service's `shells.json`, with what the data lacks filled in
    /// (`data/shell_patches.json`). Production place data overrides any other place entries.
    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        const PROD_PLACE: &str = "95721658376580";
        let mut file: File = serde_json::from_str(json)?;
        let prod = file.data.remove(PROD_PLACE);
        let mut weapons: BTreeMap<String, Vec<Shell>> = file.data.into_values().flat_map(|g| g.data).collect();
        if let Some(group) = prod {
            weapons.extend(group.data);
        }
        patch(&mut weapons);
        Ok(Self { weapons })
    }

    pub fn shells(&self, weapon: &str) -> &[Shell] {
        self.weapons.get(weapon).map_or(&[], Vec::as_slice)
    }

    /// The names a label can be compared with, each with the data's weapon it stands for: the
    /// game's display name from `data/weapon_display_names.json` when known, and the weapon's own
    /// data name as fallback.
    fn names(&self) -> impl Iterator<Item = (&str, &str)> {
        self.weapons.keys().flat_map(|name| {
            let dn = display_name(name).filter(|&d| d != name.as_str());
            dn.into_iter().map(move |d| (d, name.as_str())).chain(std::iter::once((name.as_str(), name.as_str())))
        })
    }

    /// Distance between `model` and a weapon's own data-name model, used only to break ties when
    /// two conversions share the same on-screen display name (`152mm 2A64` and `152mm 2A64M` both
    /// display `"152.4 mm 2A64"`): without cards, the base weapon whose data model matches wins.
    fn data_model_distance(data_name: &str, model: &str) -> usize {
        calibre_and_model(data_name)
            .map(|(_, m)| whole_distance(&m, model))
            .unwrap_or(usize::MAX)
    }

    /// The weapon a label on screen names.
    pub fn weapon_for_label(&self, label: &str) -> Option<&str> {
        let Some((calibre, model)) = calibre_and_model(label) else { return self.named_whole(label) };
        // Same calibre; the model closest by edit distance (the whole model, not a prefix).
        let mut scored: Vec<(usize, usize, &str)> = self
            .names()
            .filter_map(|(text, name)| {
                let (c, m) = calibre_and_model(text)?;
                let distance = whole_distance(&m, &model);
                (c == calibre).then_some((distance, Self::data_model_distance(name, &model), name))
            })
            .collect();
        scored.sort_by_key(|&(d, dd, name)| (name, d, dd));
        scored.dedup_by_key(|s| s.2);
        let best = scored.iter().map(|s| (s.0, s.1)).min()?;
        let winners: Vec<&str> = scored.iter().filter(|s| (s.0, s.1) == best).map(|s| s.2).collect();
        (best.0 <= allowed_errors(&model) && winners.len() == 1).then(|| winners[0])
    }

    /// The weapon a label names, told apart by the cards when the label fits more than one: a
    /// conversion swaps a weapon for one a letter apart (2S19: `152mm 2A64` ↔ `152mm 2A64M`), and
    /// the card names (`cards`, read prefixes) are in only one of them. Weapons of the label's
    /// calibre within one error more than `weapon_for_label` allows compete; the one with the most
    /// cards among its shells wins, then the closest model.
    pub fn weapon_for_label_and_cards(&self, label: &str, cards: &[&str]) -> Option<&str> {
        self.weapon_for_menu(label, cards, cards.len())
    }

    /// `weapon_for_label_and_cards` with the number of cards the menu shows (`shown`, read names or
    /// not): weapons the names leave tied are told apart by how many cards each shows, when only
    /// one of them shows that many.
    /// Whether any of the card names fits a shell of a weapon the label can name, within the read
    /// tolerance (a garbled read fits none).
    pub fn cards_fit_label(&self, label: &str, cards: &[&str]) -> bool {
        self.label_weapons(label).into_iter().any(|w| {
            let shells = self.shells(w);
            cards
                .iter()
                .map(|card| card.trim_end_matches(['.', '…', ' ']).trim())
                .filter(|card| !card.is_empty())
                .any(|card| shells.iter().any(|s| prefix_distance(&s.name, card) <= allowed_errors(card)))
        })
    }

    pub fn weapon_for_menu(&self, label: &str, cards: &[&str], shown: usize) -> Option<&str> {
        let Some((calibre, model)) = calibre_and_model(label) else { return self.named_whole(label).or_else(|| self.weapon_by_model_alone(label)) };
        if model.is_empty() {
            return self.weapon_of_calibre_by_cards(calibre, cards, shown);
        }
        if !self.names().any(|(text, _)| calibre_and_model(text).is_some_and(|(c, _)| c == calibre)) {
            return self.weapon_by_model_alone(label);
        }
        let allowed = allowed_errors(&model) + 1;
        // Per candidate: the cards that fit its shells within the read tolerance, how far they are
        // from them in all (the tolerance lets "3OF61" fit the 2A64's 3OF45 too: the closer
        // weapon is the one), how far the label's model is from the display/data name, and the
        // data-name tie-breaker for conversions sharing a display name when no cards decide.
        let mut scored: Vec<(usize, usize, usize, usize, &str)> = self
            .names()
            .filter_map(|(text, name)| {
                let shells = self.shells(name);
                let (c, m) = calibre_and_model(text)?;
                let distance = whole_distance(&m, &model);
                let fits: Vec<usize> = cards
                    .iter()
                    .map(|card| card.trim_end_matches(['.', '…', ' ']).trim())
                    .filter(|card| !card.is_empty())
                    .filter_map(|card| shells.iter().map(|s| prefix_distance(&s.name, card)).min().filter(|&d| d <= allowed_errors(card)))
                    .collect();
                (c == calibre).then_some((fits.len(), fits.iter().sum(), distance, Self::data_model_distance(name, &model), name))
            })
            .collect();
        scored.sort_by_key(|&(hits, near, distance, data_dist, name)| (name, distance, data_dist, std::cmp::Reverse(hits), near));
        scored.dedup_by_key(|s| s.4);
        // Cards that fit another weapon of the calibre and none of a candidate's shells rule it out:
        // a short misread label can match a wrong model by prefix while the cards name the actual
        // weapon's shells. Cards that fit no weapon leave the label to decide.
        let cards_fit = scored.iter().any(|s| s.0 > 0);
        scored.retain(|&(hits, _, distance, _, _)| distance <= allowed && (hits > 0 || !cards_fit));
        scored.sort_by_key(|&(hits, near, distance, data_dist, _)| (std::cmp::Reverse(hits), near, distance, data_dist));
        let key = |s: &(usize, usize, usize, usize, &str)| (s.0, s.1, s.2, s.3);
        match scored.as_slice() {
            [] => None,
            [only] => Some(only.4),
            [best, next, ..] if key(best) != key(next) => Some(best.4),
            [best, ..] => self.single_by_card_count(scored.iter().take_while(|s| key(s) == key(best)).map(|s| s.4), shown),
        }
    }

    /// The weapon of `calibre` whose shells the cards name most closely, for a label cut to the
    /// calibre ("152.4 mm..."): the read tolerance lets a card fit a look-alike shell of another
    /// weapon (`3OF45` and `3OF61`), so the total edit distance decides, every card counting, and
    /// only a single closest weapon is named.
    fn weapon_of_calibre_by_cards(&self, calibre: u32, cards: &[&str], shown: usize) -> Option<&str> {
        let cards: Vec<&str> = cards.iter().map(|c| c.trim_end_matches(['.', '…', ' ']).trim()).filter(|c| !c.is_empty()).collect();
        if cards.is_empty() {
            return None;
        }
        let mut scored: Vec<(usize, &str)> = Vec::new();
        for (text, name) in self.names() {
            if calibre_and_model(text).is_none_or(|(c, _)| c != calibre) || scored.iter().any(|s| s.1 == name) {
                continue;
            }
            let shells = self.shells(name);
            let total: Option<usize> = cards
                .iter()
                .map(|card| shells.iter().map(|s| prefix_distance(&s.name, card)).min().filter(|&d| d <= allowed_errors(card)))
                .sum();
            if let Some(total) = total {
                scored.push((total, name));
            }
        }
        scored.sort_by_key(|s| s.0);
        match scored.as_slice() {
            [] => None,
            [only] => Some(only.1),
            [best, next, ..] if best.0 < next.0 => Some(best.1),
            [best, ..] => self.single_by_card_count(scored.iter().take_while(|s| s.0 == best.0).map(|s| s.1), shown),
        }
    }

    /// The weapon a label names by its model alone, when its calibre is not read or names no weapon
    /// ("158 rnrnM185", "mm L62": the calibre misread or cut off at the box's left): the one weapon
    /// of the data whose model is closest within the read tolerance, the model at least three
    /// glyphs long ("M2" is a machine gun's and a mortar's), after a misread calibre or unit only:
    /// what stands before it is digits, their look-alikes and the unit's ("9M120", a missile's
    /// name, is not a 9 mm M120; "M8 Rockot Launcher" is not the torpedo's "Launcher").
    fn weapon_by_model_alone(&self, label: &str) -> Option<&str> {
        let mended = mend_unit(label);
        let mut tokens: Vec<&str> = mended.split_whitespace().collect();
        let last = tokens.pop()?;
        let stuck = last.find(|c: char| !UNIT_LOOKALIKES.contains(c)).unwrap_or(0);
        let before = tokens.concat() + &last[..stuck];
        if before.is_empty() || !before.chars().all(|c| c.is_ascii_digit() || ".ODIl|SBZ".contains(c) || UNIT_LOOKALIKES.contains(c)) {
            return None;
        }
        let model = model_token(label)?;
        let mut scored: Vec<(usize, &str)> = self
            .names()
            .filter_map(|(text, name)| {
                let (_, m) = calibre_and_model(text)?;
                let distance = whole_distance(&m, &model);
                (distance <= allowed_errors(&model)).then_some((distance, name))
            })
            .collect();
        scored.sort_unstable();
        scored.dedup_by_key(|s| s.1);
        match scored.as_slice() {
            [] => None,
            [only] => Some(only.1),
            [best, next, ..] => (best.0 < next.0).then_some(best.1),
        }
    }

    /// The cards a weapon's menu shows, as the data lists its shells: one per shell name without
    /// its charge and kind ("M107 VT" apart from "M107"; the smoke and the top-attack DM702A1
    /// apart). A mortar shows each charge as a card of its own and is counted short, so the count
    /// only breaks ties, never rules a weapon out.
    fn card_count(&self, weapon: &str) -> usize {
        let mut seen: Vec<(String, &str)> = Vec::new();
        for shell in self.shells(weapon) {
            let key = (shell.base_name(), shell.kind.as_str());
            if !seen.contains(&key) {
                seen.push(key);
            }
        }
        seen.len()
    }

    /// Of weapons the names leave tied, the only one showing `shown` cards.
    fn single_by_card_count<'a>(&self, tied: impl Iterator<Item = &'a str>, shown: usize) -> Option<&'a str> {
        if shown == 0 {
            return None;
        }
        let mut fitting = tied.filter(|weapon| self.card_count(weapon) == shown);
        let first = fitting.next()?;
        fitting.next().is_none().then_some(first)
    }

    /// The weapon a label without a calibre names: one of the weapons whose display or data name
    /// carries no calibre in millimetres (such as `"M8 Rocket Launcher"` for `M8 Rocket` or
    /// `"Rocketetet"`), compared whole within the read tolerance, when one is closest. Guided
    /// missiles are left out: no ballistic solution fits them.
    fn named_whole(&self, label: &str) -> Option<&str> {
        let read = label.trim();
        let length = |t: &str| t.chars().filter(|c| *c != ' ').count();
        if length(read) < 4 {
            return None;
        }
        let mut scored: Vec<(usize, &str)> = self
            .names()
            .filter(|&(text, name)| {
                let shells = self.shells(name);
                calibre_and_model(text).is_none() && (shells.is_empty() || !shells.iter().all(|s| s.kind.contains("MISSILE")))
            })
            .map(|(text, name)| (whole_distance(text, read), name))
            .collect();
        scored.sort_by_key(|&(d, name)| (name, d));
        scored.dedup_by_key(|s| s.1);
        let best = scored.iter().map(|s| s.0).min()?;
        let winners: Vec<&str> = scored.iter().filter(|s| s.0 == best).map(|s| s.1).collect();
        (best <= allowed_errors(read) && winners.len() == 1).then(|| winners[0])
    }

    /// The weapons a label can name: its calibre, the model within one error more than
    /// `weapon_for_label` allows (a conversion's weapon is a letter apart from the original's).
    pub fn label_weapons(&self, label: &str) -> Vec<&str> {
        let Some((calibre, model)) = calibre_and_model(label) else { return self.named_whole(label).into_iter().collect() };
        // Cut to the calibre alone: every weapon of it.
        let allowed = if model.is_empty() { usize::MAX } else { allowed_errors(&model) + 1 };
        let mut out: Vec<&str> = self
            .names()
            .filter(|(text, _)| {
                calibre_and_model(text).is_some_and(|(c, m)| c == calibre && whole_distance(&m, &model) <= allowed)
            })
            .map(|(_, name)| name)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The artillery weapons of the data (`is_artillery_weapon`): whose cards to compare a card
    /// with when the weapon label cannot be read (a game notice over it, a new weapon).
    pub fn artillery_weapons(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.weapons.keys().map(String::as_str).filter(|w| is_artillery_weapon(w)).collect();
        out.sort_unstable();
        out
    }

    /// The muzzle velocities (m/s, rounded) the shells of these weapons fly at, every artillery
    /// weapon's when none is given: what a card's VEL value can be.
    pub fn card_velocities(&self, weapons: &[&str]) -> Vec<u32> {
        let all;
        let weapons = if weapons.is_empty() {
            all = self.artillery_weapons();
            &all[..]
        } else {
            weapons
        };
        let mut out: Vec<u32> = weapons.iter().flat_map(|w| self.shells(w)).map(|s| s.velocity.round() as u32).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// What a card of these weapons can show for a shell flying at `velocity` (every shell when
    /// not read): the name, the name without a trailing charge ("M107 High Charge" as "M107"),
    /// and either cut short with "..." after any number of its characters (a card cuts a name too
    /// long for it: "M107 High...", "Mediu..."). Whole strings to compare a card's name with.
    /// No weapons (the label not read): every artillery weapon's, when the velocity is read.
    pub fn card_texts(&self, weapons: &[&str], velocity: Option<u32>) -> Vec<String> {
        let all;
        let weapons = match (weapons.is_empty(), velocity) {
            (false, _) => weapons,
            (true, Some(_)) => {
                all = self.artillery_weapons();
                &all[..]
            }
            (true, None) => return Vec::new(),
        };
        let mut out: Vec<String> = Vec::new();
        let mut push = |t: String| {
            if !out.contains(&t) {
                out.push(t);
            }
        };
        for shell in weapons.iter().flat_map(|w| self.shells(w)) {
            if velocity.is_some_and(|v| (shell.velocity - f64::from(v)).abs() >= 0.5) {
                continue;
            }
            for name in [shell.name.clone(), shown_name(shell)] {
                let chars: Vec<char> = name.chars().collect();
                for n in 1..chars.len() {
                    let cut: String = chars[..n].iter().collect();
                    let cut = cut.trim_end();
                    if cut.chars().filter(|c| *c != ' ').count() >= 2 {
                        push(format!("{cut}..."));
                    }
                }
                push(name);
            }
        }
        out
    }

    /// The weapon labels the screen shows for the data's weapons: from the game's display-name
    /// table (`data/weapon_display_names.json`) when known, falling back to `"<calibre> mm <model>"`
    /// for weapons not yet listed there. Guided-missile-only weapons without a millimetre calibre
    /// are excluded. What the gunner's weapon box is compared with whole.
    pub fn label_texts(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |label: String| {
            if !out.contains(&label) {
                out.push(label);
            }
        };
        for (name, shells) in &self.weapons {
            let missiles_only = !shells.is_empty() && shells.iter().all(|s| s.kind.contains("MISSILE"));
            if let Some(shown) = display_name(name) {
                if missiles_only && calibre_and_model(shown).is_none() {
                    continue;
                }
                push(shown.to_owned());
                continue;
            }
            let tokens: Vec<&str> = name.split_whitespace().collect();
            let is_calibre = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == '.') && t.starts_with(|c: char| c.is_ascii_digit());
            // "155mm" as one token, or "88 mm" as two.
            let found = tokens.iter().enumerate().find_map(|(i, t)| match t.strip_suffix("mm") {
                Some(c) if is_calibre(c) => Some((c, i, i + 1)),
                _ if *t == "mm" && i > 0 && is_calibre(tokens[i - 1]) => Some((tokens[i - 1], i - 1, i + 1)),
                _ => None,
            });
            let Some((calibre, from, to)) = found else {
                if calibre_and_model(name).is_none() && is_artillery_weapon(name) && !missiles_only {
                    push(name.clone());
                }
                continue;
            };
            let model: Vec<&str> = tokens[..from].iter().chain(&tokens[to..]).copied().collect();
            if model.is_empty() {
                continue;
            }
            push(format!("{calibre} mm {}", model.join(" ")));
        }
        out
    }

    /// Shells of `weapon` of data type `kind` ("HE", "TIME FUZE", ...) at `charge`: what the
    /// loaded slot's icon and charge bags on the gunner's bar leave (one ballistic choice on every
    /// artillery weapon of the data).
    pub fn shells_of_kind(&self, weapon: &str, kind: &str, charge: Option<ChargeLevel>) -> Vec<&Shell> {
        self.shells(weapon).iter().filter(|s| s.kind == kind && s.charge() == charge).collect()
    }

    /// Shells of `weapon` a card can show: `velocity` if read, the selected `charge` in the name
    /// (`None`: a card without charges, whose names carry none when the weapon has such shells),
    /// and of those the names closest to `prefix` (the cut name read; trailing dots dropped).
    pub fn card_candidates(&self, weapon: &str, prefix: &str, velocity: Option<u32>, charge: Option<ChargeLevel>) -> Vec<&Shell> {
        let all: Vec<&Shell> = self.shells(weapon).iter().collect();
        let by_velocity: Vec<&Shell> = match velocity {
            Some(v) => all.iter().copied().filter(|s| (s.velocity - f64::from(v)).abs() < 0.5).collect(),
            None => all,
        };
        let charged: Vec<&Shell> = match charge {
            Some(c) => by_velocity.iter().copied().filter(|s| s.name.contains(c.word())).collect(),
            None => by_velocity.iter().copied().filter(|s| !s.name.contains("Charge")).collect(),
        };
        let pool = if charged.is_empty() { by_velocity } else { charged };
        let read = prefix.trim();
        let cut = read.ends_with(['.', '…']);
        let prefix = read.trim_end_matches(['.', '…', ' ']).trim();
        let scored: Vec<(usize, &Shell)> = pool.into_iter().map(|s| (prefix_distance(&s.name, prefix), s)).collect();
        let Some(best) = scored.iter().map(|s| s.0).min() else { return Vec::new() };
        if best > allowed_errors(prefix) {
            return Vec::new();
        }
        let tied: Vec<&Shell> = scored.into_iter().filter(|s| s.0 == best).map(|s| s.1).collect();
        // A text not cut short is the card's whole name, and a card may show a name ending in its
        // charge without it ("M107 High Charge" as "M107", the fuzed "M107 High Charge VT" as
        // "M107 High..."; not every one: "M49A2 Low..."): of tied shells, those whose name so
        // shortened is the text. The HE M107 and its fuzed kin fly as far only at Low (lifetimes
        // 45 s against 30 and 20 at Medium and High in the wiki data).
        if !cut && tied.len() > 1 {
            let whole: Vec<(usize, &Shell)> = tied.iter().map(|s| (whole_distance(&s.name, prefix).min(whole_distance(&shown_name(s), prefix)), *s)).collect();
            if let Some(b) = whole.iter().map(|s| s.0).min().filter(|&b| b <= allowed_errors(prefix)) {
                return whole.into_iter().filter(|s| s.0 == b).map(|s| s.1).collect();
            }
        }
        tied
    }
}

impl AmmoData {
    /// The same shell at each of its charges (`shell` itself included), Low to High; just
    /// `shell` when it has no charges.
    pub fn charge_family<'a>(&'a self, weapon: &str, shell: &'a Shell) -> Vec<&'a Shell> {
        if shell.charge().is_none() {
            return vec![shell];
        }
        let base = shell.base_name();
        let mut family: Vec<&Shell> = self.shells(weapon).iter().filter(|s| s.charge().is_some() && s.base_name() == base).collect();
        family.sort_by_key(|s| s.charge().map(|c| c as u8));
        family
    }
}

/// Of shells that fly alike, the one that stands for them when nothing says which it is: not one
/// that spreads bomblets (its footprint would claim what was never read), then the one with the
/// smaller blast (one without blast data after those with it), then the shortest name (fuze
/// variants such as HE, VT and PF).
pub fn stand_in<'a>(shells: impl IntoIterator<Item = &'a Shell>) -> Option<&'a Shell> {
    let reach = |s: &Shell| s.explosive.as_ref().map_or(f64::INFINITY, |e| e.radius);
    shells.into_iter().min_by(|a, b| {
        (a.cluster.is_some(), reach(a)).partial_cmp(&(b.cluster.is_some(), reach(b))).unwrap_or(std::cmp::Ordering::Equal).then(a.name.len().cmp(&b.name.len()))
    })
}

/// Whether the shells fly alike (same velocity, gravity, drag and lifetime).
pub fn same_ballistics(shells: &[&Shell]) -> bool {
    shells.windows(2).all(|w| w[0].velocity == w[1].velocity && w[0].ballistics == w[1].ballistics)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &str = r#"{"data":{"game":{"data":{
        "155mm M284":[
            {"name":"M107 High Charge","velocity":684,"type":"HE","ballistics":{"gravity":9.81,"lifetime":20,"dragConstant":7.954243e-05}},
            {"name":"M107 High Charge VT","velocity":684,"type":"TIME FUZE","ballistics":{"gravity":9.81,"lifetime":20,"dragConstant":7.954243e-05}},
            {"name":"M107 Low Charge","velocity":171,"type":"HE","ballistics":{"gravity":9.81,"lifetime":45,"dragConstant":3.4496436e-05}},
            {"name":"M110 High Charge","velocity":684,"type":"SMOKE","ballistics":{"gravity":9.81,"lifetime":45,"dragConstant":0.00115189828}}],
        "155mm L62":[
            {"name":"DM702A1","velocity":1015,"type":"Top Attack Shell","ballistics":{"gravity":9.81,"lifetime":60}},
            {"name":"DM702A1 High Charge","velocity":1015,"type":"SMOKE","ballistics":{"gravity":9.81,"lifetime":45,"dragConstant":9.7120835e-05}}],
        "152mm 2A64":[], "152mm 2A64M":[], "60mm M2":[], "12.7mm M2":[], "227mm M269":[]
    }}}}"#;

    #[test]
    fn shells_convert_like_the_upstream_calculator() {
        let shell: Shell = serde_json::from_str(
            r#"{"name":"3VO28 Low Charge","velocity":207,"type":"CLUSTER","ballistics":{"gravity":9.81,"lifetime":45,"dragConstant":0.009072919583567323},
               "explosive":{"killRadius":0.52,"mass":0.067049,"radius":9.8},"cluster":{"submunitions":42,"deployFactor":0.8,"dispersion":20}}"#,
        )
        .expect("json");
        let p = shell.projectile();
        assert_eq!(p.explosive_mass, Some(0.067));
        assert_eq!((p.submunitions, p.submunition_deploy_factor, p.submunition_angular_dispersion), (Some(42.0), Some(0.8), Some(20.0)));
        let plain: Shell = serde_json::from_str(r#"{"name":"DM702A1","velocity":1015,"ballistics":{"gravity":9.81,"lifetime":60}}"#).expect("json");
        assert_eq!(plain.projectile().drag_constant, None);
        assert_eq!(shell.base_name(), "3VO28");
    }

    /// What the data lacks is filled in (`data/shell_patches.json`); what it has is kept.
    #[test]
    fn missing_cluster_values_are_filled_in() {
        let data = |cluster: &str| {
            let shell = format!(r#"{{"name":"Incendiary","velocity":180,"type":"INCENDIARY","ballistics":{{"gravity":9.81,"lifetime":30}}{cluster}}}"#);
            AmmoData::from_json(&format!(r#"{{"data":{{"game":{{"data":{{"220mm TOS-1A":[{shell}]}}}}}}}}"#)).expect("data")
        };
        let patched = data("");
        let c = patched.shells("220mm TOS-1A")[0].cluster.as_ref().expect("patched");
        assert_eq!((c.submunitions, c.deploy_factor, c.dispersion), (35.0, 0.7, 25.0));
        assert_eq!(patched.shells("220mm TOS-1A")[0].projectile().split(), Some((0.7, 25.0)));
        let own = data(r#","cluster":{"submunitions":50,"deployFactor":0.6,"dispersion":10}"#);
        assert_eq!(own.shells("220mm TOS-1A")[0].cluster.as_ref().map(|c| c.submunitions), Some(50.0));
    }

    /// The TOS-1A's three rockets fly alike: unread, they stand as the plain high-explosive one,
    /// never as the incendiary whose bomblets spread; fuze variants as the shortest name.
    #[test]
    fn a_shell_standing_for_several_spreads_nothing_and_claims_least() {
        let shell = |name: &str, radius: f64, cluster: bool| Shell { name: name.into(), velocity: 180.0, kind: "ROCKET".into(), ballistics: Ballistics { gravity: 9.81, lifetime: 30.0, drag: 1e-4 }, explosive: Some(Explosive { mass: 1.0, radius, kill_radius: 1.0 }), cluster: cluster.then(|| Cluster { submunitions: 35.0, deploy_factor: 0.7, dispersion: 25.0 }), dispersion: Some(0.1) };
        let shells = [shell("Thermobaric", 139.6, false), shell("Incendiary", 28.3, true), shell("Blast fragmentation", 66.8, false)];
        assert_eq!(stand_in(&shells).map(|s| s.name.as_str()), Some("Blast fragmentation"));
        let fuzes = [shell("M107 VT", 50.0, false), shell("M107", 50.0, false)];
        assert_eq!(stand_in(&fuzes).map(|s| s.name.as_str()), Some("M107"));
        assert_eq!(stand_in(&shells[1..2]).map(|s| s.name.as_str()), Some("Incendiary"));
        // Smoke without blast data does not stand for the high explosive.
        let smoke = Shell { explosive: None, ..shell("M110", 0.0, false) };
        assert_eq!(stand_in([&smoke, &shell("M107 HE", 50.0, false)]).map(|s| s.name.as_str()), Some("M107 HE"));
    }

    /// A gun takes its own entry, by whether it is on a vehicle where it is carried both ways; one
    /// without takes a related gun's, or the default.
    #[test]
    fn launch_points_come_from_the_table() {
        let (emplaced, from) = launch_point_for("122mm D-30", Some(false));
        assert_eq!((emplaced.height_m, emplaced.arm_m, from), (1.4, 8.76, None));
        let (carried, _) = launch_point_for("122mm D-30", Some(true));
        assert_eq!((carried.height_m, carried.arm_m), (2.02, 5.47));
        assert_eq!(launch_point("122mm D-30").0, emplaced);
        assert_eq!(launch_point("60 mm Soltam Mortar").1, Some("60mm M2"));
        assert_eq!(launch_point("M8 Rocket"), (mtc_ballistics::LaunchPoint::fixed(2.5, 13.5), Some("default")));
        // The mortar whose model misses more keeps the constant it had.
        assert_eq!(launch_point("F-82 Automatic Mortar"), (mtc_ballistics::LaunchPoint::fixed(0.0, 4.5), None));
        for w in &WeaponTable::current().weapons {
            let (point, _) = launch_point(&w.name);
            assert!(point.height_m > -1.0 && point.height_m < 4.0 && point.ahead_m > -8.0 && point.ahead_m < 24.0, "{} {point:?}", w.name);
        }
    }

    #[test]
    fn seats_that_keep_their_place_against_the_gun_move_the_arrow() {
        assert_eq!(seat_offset("155mm M185", Some(true), CrewSeat::Loader), Some((0.1, 1.4)));
        // The Centurion's and the Churchill's loaders sit on opposite sides: left alone.
        assert_eq!(seat_offset("L9A1 165mm", Some(true), CrewSeat::Loader), None);
        assert_eq!(seat_offset("122mm D-30", Some(false), CrewSeat::Loader), Some((0.0, 2.2)));
        assert_eq!(seat_offset("203mm 2A44", Some(true), CrewSeat::Loader), None);
        assert_eq!(seat_offset("152mm 2A64", Some(true), CrewSeat::Loader), Some((-0.7, 0.1)));
        assert!(CrewSeat::Loader.offset_checked());
        assert!([CrewSeat::Commander, CrewSeat::Driver, CrewSeat::BowGunner].into_iter().all(|s| !s.offset_checked()));
        let gunner = launch_point("155mm M185").0;
        let loader = gunner.from_seat(0.1, 1.4);
        assert_eq!((loader.ahead_m, loader.right_m), (gunner.ahead_m - 0.1, gunner.right_m - 1.4));
        assert_eq!(loader.muzzle(0.0).1, gunner.muzzle(0.0).1);
    }

    #[test]
    fn checked_elevation_ranges_follow_the_weapon() {
        assert_eq!(elevation_limits("155mm M284"), Some((-3.0, 75.0)));
        assert_eq!(elevation_limits("152mm 2A64"), Some((-3.0, 52.0)));
        assert_eq!(elevation_limits("60mm M2"), Some((40.0, 85.0)));
        // The converted 2S19 (2S33) reads the 2A64's range, not the wiki's -3..70 joined with the 2S43.
        assert_eq!(elevation_limits("152mm 2A64M"), Some((-3.0, 52.0)));
        // Not checked against the readout: the wiki's range (the 2S7, M270, BM-21).
        assert_eq!(elevation_limits("203mm 2A44"), Some((-0.01, 60.0)));
        assert_eq!(elevation_limits("227mm M269"), Some((0.0, 45.0)));
        assert_eq!(elevation_limits("122mm Grad"), Some((-15.0, 55.0)));
        // A mortar whose wiki range counts from its rest: none until the readout has shown it.
        assert_eq!(elevation_limits("120mm M120"), None);
    }

    #[test]
    fn weapon_table_from_the_wiki_matches_the_compiled_one() {
        let snapshot = "../../reference/wiki/production-1.0.0/20261117";
        if !std::path::Path::new(snapshot).is_dir() {
            eprintln!("skipped: the wiki data snapshot is not on this machine");
            return;
        }
        let read =|f: &str| std::fs::read_to_string(format!("{snapshot}/{f}")).expect(f);
        let (vehicles, placeables) = (read("vehicles.json"), read("placeables.json"));
        assert_eq!(WeaponTable::from_wiki(&[&vehicles, &placeables]).expect("table"), WeaponTable::compiled());
    }

    /// Weapons the data names without a calibre are read by their whole name (the RSZO's
    /// "Rocketetet", once misread "Rocketotet"); a guided missile is not decided.
    #[test]
    fn weapons_named_without_a_calibre_are_matched_whole() {
        let path = "../../reference/wiki/production-1.0.0/20261117/shells.json";
        let Ok(json) = std::fs::read_to_string(path) else {
            eprintln!("skipped: the wiki data snapshot is not on this machine");
            return;
        };
        let data = AmmoData::from_json(&json).expect("shells");
        for label in ["Rocketetet", "Rocketotet", "Rocket etet"] {
            assert_eq!(data.weapon_for_label_and_cards(label, &[]), Some("Rocketetet"), "{label}");
        }
        assert_eq!(data.weapon_for_label("TT-250 Tank Torpedo"), Some("TT-250 Tank Torpedo"));
        assert_eq!(data.weapon_for_label_and_cards("FB-10A", &[]), None, "a guided missile");
        assert_eq!(data.weapon_for_label("155 mm M185"), Some("155mm M185"), "calibres as before");
        let labels = data.label_texts();
        assert!(labels.iter().any(|l| l == "Rocketetet") && !labels.iter().any(|l| l == "FB-10A"));
    }

    /// Weapons whose on-screen display name differs from the shell data's name (`TT-250 Tank
    /// Torpedo` → `"420mm Rocket Launcher"`, `M8 Rocket` → `"M8 Rocket Launcher"`) are matched via
    /// the compiled display-name table.
    #[test]
    fn screen_names_unlike_the_data_name_their_weapon() {
        let path = "../../reference/wiki/production-1.0.0/20261117/shells.json";
        let Ok(json) = std::fs::read_to_string(path) else {
            eprintln!("skipped: the wiki data snapshot is not on this machine");
            return;
        };
        let data = AmmoData::from_json(&json).expect("shells");
        for label in ["420mm Rocket Launcher", "420 mm Rocket Launcher", "420mm Rockot Launcher", "420mm Pocket Launcher", "420mm Pockef Launcher"] {
            assert_eq!(data.weapon_for_label(label), Some("TT-250 Tank Torpedo"), "{label}");
            assert_eq!(data.weapon_for_label_and_cards(label, &[]), Some("TT-250 Tank Torpedo"), "{label}");
            assert_eq!(data.label_weapons(label), ["TT-250 Tank Torpedo"], "{label}");
        }
        assert!(data.label_texts().iter().any(|l| l == "420mm Rocket Launcher"));
        assert_eq!(data.weapon_for_label("420 mm M269"), None, "another 420 mm model");
        for label in ["M8 Rocket Launcher", "M8 Rockot Launcher"] {
            assert_eq!(data.weapon_for_label(label), Some("M8 Rocket"), "{label}");
            assert_eq!(data.weapon_for_label_and_cards(label, &[]), Some("M8 Rocket"), "{label}");
            assert_eq!(data.label_weapons(label), ["M8 Rocket"], "{label}");
        }
        assert!(data.label_texts().iter().any(|l| l == "M8 Rocket Launcher"));
    }

    #[test]
    fn artillery_weapons_are_told_from_tank_guns() {
        for weapon in ["152mm 2A64", "152mm 2A64M", "155mm M284", "122mm Grad", "227mm M269", "60mm M2", "122mm D-30", "M8 Rocket"] {
            assert!(is_artillery_weapon(weapon), "{weapon}");
        }
        for weapon in ["76mm M7", "90mm M3", "57 mm 6pdr OQF", "100mm 2A70"] {
            assert!(!is_artillery_weapon(weapon), "{weapon}");
        }
    }

    #[test]
    fn labels_the_screen_shows_for_data_names() {
        let d = AmmoData::from_json(
            r#"{"data":{"game":{"data":{
                "L9A1 165mm":[], "155mm M284":[], "152mm 2A64":[], "152mm 2A33":[],
                "88 mm PaK 43/2 L/71":[], "7.62mm MG3":[], "M8 Rocket":[], "7.5 cm PaK 40 L/46":[]
            }}}}"#,
        )
        .expect("json");
        let mut labels = d.label_texts();
        labels.sort();
        assert_eq!(
            labels,
            [
                "152 mm 2A33",
                "152.4 mm 2A64",
                "155 mm M284",
                "165 mm L9A1",
                "7.5 cm PaK40 L/46",
                "7.62 mm MG3",
                "8.8 cm KwK43/2 L/71",
                "M8 Rocket Launcher",
            ]
        );
        assert!(!labels.iter().any(|l| l == "152.4 mm 2A33"), "no bogus 152.4 mm 2A33");
        assert_eq!(d.weapon_for_label("M8 Rocket Launcher"), Some("M8 Rocket"));
        assert_eq!(d.weapon_for_label("152 mm 2A33"), Some("152mm 2A33"));
    }

    #[test]
    fn model_first_names_and_label_changes() {
        // The data writes some names model first; the screen writes calibre first.
        let d = AmmoData::from_json(
            r#"{"data":{"game":{"data":{
                "L9A1 165mm":[{"name":"L33A1","velocity":259,"ballistics":{"gravity":9.81,"lifetime":20}}],
                "155mm M185":[{"name":"M107 Low Charge","velocity":171,"ballistics":{"gravity":9.81,"lifetime":45}}]
            }}}}"#,
        )
        .expect("json");
        assert_eq!(d.weapon_for_label("165 mm L9A1"), Some("L9A1 165mm"));
        // Misreadings seen in play name the same weapon, so the HUD keeps its loaded shell.
        assert_eq!(d.weapon_for_label("165 mm L941"), Some("L9A1 165mm"));
        assert_eq!(d.weapon_for_label("165 mm 29A1"), Some("L9A1 165mm"));
        assert_eq!(d.weapon_for_label_and_cards("165 mm L9A1", &["M107High..."]), Some("L9A1 165mm"));
        // One misread glyph is the same label; another gun is not.
        assert!(same_weapon_label("152.4 mm 2A64", "152.4 mm 2A6A"));
        assert!(same_weapon_label("155 mm M185", "155 mm M185"));
        assert!(!same_weapon_label("155 mm M185", "165 mm L9A1"));
        assert!(!same_weapon_label("155 mm M185", "155 mm M284"));
        // A label cut off is the same weapon; the whole label or another gun is not cut off.
        assert!(cut_off_label("152.4 mm 2", "152.4 mm 2A64"));
        assert!(cut_off_label("122 mm D-3", "122 mm D-30"));
        assert!(!cut_off_label("152.4 mm 2A64", "152.4 mm 2A64"));
        assert!(!cut_off_label("155 mm M2", "152.4 mm 2A64"));
        assert!(!cut_off_label("00171ffY5k??????", "152.4 mm 2A64"));
    }

    /// Labels as read at sizes where the unit or the calibre comes out wrong (from the statistics):
    /// the unit's look-alike letters taken for "mm", a calibre misread or cut off left to the model
    /// alone when it is the data's only one.
    #[test]
    fn misread_units_and_calibres() {
        let shell = r#"[{"name":"X","type":"HE","velocity":300,"ballistics":{"gravity":9.81,"lifetime":45}}]"#;
        let names = ["152mm 2A64", "152mm 2A64M", "155mm M185", "155mm M284", "155mm L62", "203mm 2A44", "12.7mm M2", "60mm M2", "125mm 2A46M-1", "7.2 in T37", "120mm M120", "9M120 Ataka"];
        let json = format!(r#"{{"data":{{"game":{{"data":{{{}}}}}}}}}"#, names.iter().map(|n| format!(r#""{n}":{shell}"#)).collect::<Vec<_>>().join(","));
        let d = AmmoData::from_json(&json).expect("json");
        let w = |label: &str| d.weapon_for_menu(label, &[], 0);
        for (label, weapon) in [
            ("152.4 roon2A64", "152mm 2A64"),
            ("152.4 onrn2A64", "152mm 2A64"),
            ("152.4 onon2A64", "152mm 2A64"),
            ("152.4 roro2A64", "152mm 2A64"),
            ("155 rnrnM185", "155mm M185"),
            ("155nnmM185", "155mm M185"),
            ("155 rnnhL62", "155mm L62"),
            ("155 rnnnL62", "155mm L62"),
            ("2D3nnro2A44", "203mm 2A44"),
            ("203itnm 2A44", "203mm 2A44"),
            ("158 rnrnM185", "155mm M185"),
            ("1nm L62", "155mm L62"),
            ("mm L62", "155mm L62"),
            ("im M185", "155mm M185"),
            ("155 mm M284", "155mm M284"),
            ("7.2 in T37", "7.2 in T37"),
        ] {
            assert_eq!(w(label), Some(weapon), "{label}");
        }
        for label in ["9M120", ".50 Cal M2", "xk .", "60 mm M2 X", "152.4 mm...", "M8 Rockot Launcher", "Orn0ane Mcirtar"] {
            assert_ne!(w(label), Some("155mm M185"), "{label}");
        }
        assert_eq!(w(".50 Cal M2"), Some("12.7mm M2"), "display name of 12.7mm M2");
        assert_eq!(w("99 mm M2"), None, "M2 is two weapons'");
        assert_ne!(w("9M120"), Some("120mm M120"), "not the 120 mm mortar");
        assert_eq!(w("xk ."), None);
    }

    /// Cards cut too short to tell the 152 mm weapons' HE shells apart: the number of cards decides
    /// when only one weapon shows that many; a mortar showing each charge as a card is not ruled
    /// out by its count.
    #[test]
    fn the_card_count_breaks_a_tie_of_names() {
        let shell = |name: &str, kind: &str| format!(r#"{{"name":"{name}","type":"{kind}","velocity":300,"ballistics":{{"gravity":9.81,"lifetime":45}}}}"#);
        let weapon = |name: &str, shells: &[(&str, &str)]| {
            let list: Vec<String> = shells.iter().flat_map(|&(n, k)| ["Low", "Medium", "High"].map(|c| shell(&format!("{n} {c} Charge"), k))).collect();
            format!(r#""{name}":[{}]"#, list.join(","))
        };
        let json = format!(
            r#"{{"data":{{"game":{{"data":{{{},{},{},{}}}}}}}}}"#,
            weapon("152mm 2A64", &[("3OF45", "HE"), ("3OF45 Proxy", "PROXIMITY FUZE")]),
            weapon("152mm 2A64M", &[("3OF61", "HE"), ("3OF61 Proxy", "PROXIMITY FUZE"), ("3VO28", "CLUSTER")]),
            weapon("152mm M-69", &[("3BK20", "HEAT-FS"), ("3BM16", "APFSDS"), ("3OF31", "HE")]),
            weapon("60mm M2", &[("M49A2", "HE")]),
        );
        let d = AmmoData::from_json(&json).expect("json");
        assert_eq!(d.card_count("152mm 2A64"), 2);
        assert_eq!(d.card_count("152mm 2A64M"), 3);
        assert_eq!(d.weapon_for_menu("152.4 mm...", &["3OF...", "3OF..."], 2), Some("152mm 2A64"));
        assert_eq!(d.weapon_for_menu("152.4 mm...", &["3OF...", "3OF..."], 3), None, "two weapons show three cards");
        assert_eq!(d.weapon_for_menu("152.4 mm...", &["3OF..."], 2), Some("152mm 2A64"), "a card not read still counts");
        assert_eq!(d.weapon_for_menu("152.4 mm...", &["3OF45", "3OF45 Proxy"], 3), Some("152mm 2A64"), "names decide before the count");
        assert_eq!(d.weapon_for_menu("60 mm M2", &["M49A2 Low Charge", "M49A2 Medium Charge", "M49A2 High Charge"], 3), Some("60mm M2"));
        // A garbled card (the menu fading in) fits no shell of the label's weapons; real ones do.
        assert!(!d.cards_fit_label("152.4 mm 2A64", &["IIlllll?"]));
        assert!(!d.cards_fit_label("152.4 mm 2A64", &["ur1i?d1r?????"]));
        assert!(d.cards_fit_label("152.4 mm 2A64", &["3VO28", "3OF61"]));
        assert!(d.cards_fit_label("152.4 mm 2A64", &["3OF4..."]));
    }

    #[test]
    fn cards_tell_a_converted_weapon_apart() {
        let d = AmmoData::from_json(
            r#"{"data":{"game":{"data":{
                "152mm 2A64":[{"name":"3OF45 Low Charge","velocity":207,"ballistics":{"gravity":9.81,"lifetime":45}},
                              {"name":"3OF45 Proxy Low Charge","velocity":207,"ballistics":{"gravity":9.81,"lifetime":45}}],
                "152mm 2A64M":[{"name":"3OF61 Low Charge","velocity":207,"ballistics":{"gravity":9.81,"lifetime":45}},
                               {"name":"3VO28 Low Charge","velocity":207,"ballistics":{"gravity":9.81,"lifetime":45}}]
            }}}}"#,
        )
        .expect("json");
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm 2A64", &["3vO28", "3OF61"]), Some("152mm 2A64M"));
        // One card read: "3OF61" fits the 2A64's 3OF45 within the tolerance too; the 2A64M's own
        // is closer (a 2S33 flipped to the 2A64 and back in a live game).
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm 2A64", &["3OF61"]), Some("152mm 2A64M"));
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm 2A64", &["3OF45"]), Some("152mm 2A64"));
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm 2A64", &["3OF45 Proxy", "3OF45"]), Some("152mm 2A64"));
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm 2A64", &[]), Some("152mm 2A64"));
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm 2A64M", &[]), Some("152mm 2A64M"));
        // Cut to the calibre ("152.4 mm..." with the text size raised): the cards alone decide,
        // and without cards nothing is named.
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm...", &["3OF45 Proxy", "3OF45"]), Some("152mm 2A64"));
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm...", &["3VO28"]), Some("152mm 2A64M"));
        // Both cards also fit the other weapon's 3OF61 within the read tolerance: the closer one wins.
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm...", &["3OF45...", "3OF45"]), Some("152mm 2A64"));
        assert_eq!(d.weapon_for_label_and_cards("152.4 mm...", &[]), None);
        assert_eq!(d.weapon_for_label("152.4 mm..."), None);
        assert_eq!(d.label_weapons("152.4 mm..."), vec!["152mm 2A64", "152mm 2A64M"], "the cards are compared with both");
        // Still the weapon in use when it was named in full before.
        assert!(cut_off_label("152.4 mm...", "152.4 mm 2A64"));
    }

    #[test]
    fn cards_of_another_weapon_overrule_a_short_label() {
        let d = AmmoData::from_json(
            r#"{"data":{"game":{"data":{
                "155mm M284":[{"name":"M107 High Charge","velocity":684,"ballistics":{"gravity":9.81,"lifetime":45}},
                              {"name":"M110 High Charge","velocity":684,"ballistics":{"gravity":9.81,"lifetime":45}}],
                "155mm L62":[{"name":"DM121 High Charge","velocity":945,"ballistics":{"gravity":9.81,"lifetime":45}}]
            }}}}"#,
        )
        .expect("json");
        // "155 mm M284" misread short at 100 %: its prefix fits the L62, its cards the M284.
        assert_eq!(d.weapon_for_label_and_cards("155 mm L", &["M107Higb...", "M110"]), None);
        // Cards no weapon has leave the label to decide.
        assert_eq!(d.weapon_for_label_and_cards("155 mm L62", &["XM1156"]), Some("155mm L62"));
        assert_eq!(d.weapon_for_label_and_cards("155 mm M284", &["M107 High..."]), Some("155mm M284"));
    }

    #[test]
    fn labels_name_their_weapons() {
        let d = AmmoData::from_json(DATA).expect("json");
        assert_eq!(d.weapon_for_label("1SS mm M284"), Some("155mm M284"));
        assert_eq!(d.weapon_for_label("152.4 mm 2A64"), Some("152mm 2A64"));
        assert_eq!(d.weapon_for_label("60 mm M2"), Some("60mm M2"));
        assert_eq!(d.weapon_for_label("227mm M269"), Some("227mm M269"));
        assert_eq!(d.weapon_for_label("75 mm M2"), None);
        // Unread '?' glyphs count as errors rather than matching any model for free.
        assert_eq!(d.weapon_for_label("155 mm N?? ???"), None);
        assert_eq!(d.weapon_for_menu("155 mm N?? ???", &["M26AI", "M3IA2"], 2), None);
        assert_eq!(d.weapon_for_menu("155 mm L??", &[], 0), None);
        assert_eq!(d.weapon_for_menu("L?? 155mm", &[], 0), None);
        assert_eq!(d.weapon_for_menu("?? 60mm", &[], 0), None);
        assert_eq!(d.weapon_for_label("155 mm M28?"), Some("155mm M284"));
    }

    /// The M185's 155 mm shells as the wiki data had them: the fuzed M107 lives 20 s at High, the
    /// HE one 45 s. The card "M107" is the HE shell; "M107 High..." any of the three (in the game
    /// only the M110 card showed charge marks).
    #[test]
    fn a_whole_card_name_is_not_its_fuzed_kin() {
        let d = AmmoData::from_json(
            r#"{"data":{"game":{"data":{"155mm M185":[
            {"name":"M107 High Charge","velocity":684,"type":"HE","ballistics":{"gravity":9.81,"lifetime":45,"dragConstant":7.954243e-05}},
            {"name":"M107 High Charge VT","velocity":684,"type":"TIME FUZE","ballistics":{"gravity":9.81,"lifetime":20,"dragConstant":7.954243e-05}},
            {"name":"M107 High Charge PF","velocity":684,"type":"PROXIMITY FUZE","ballistics":{"gravity":9.81,"lifetime":20,"dragConstant":7.954243e-05}},
            {"name":"M110 High Charge","velocity":684,"type":"SMOKE","ballistics":{"gravity":9.81,"lifetime":45,"dragConstant":0.00115189828}}]}}}}"#,
        )
        .expect("json");
        let names = |c: Vec<&Shell>| c.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(d.card_candidates("155mm M185", "M107", Some(684), Some(ChargeLevel::High))), ["M107 High Charge"]);
        let cut = d.card_candidates("155mm M185", "M107High...", Some(684), Some(ChargeLevel::High));
        assert_eq!(names(cut.clone()), ["M107 High Charge", "M107 High Charge VT", "M107 High Charge PF"]);
        assert!(!same_ballistics(&cut));
        assert_eq!(names(d.card_candidates("155mm M185", "M110", Some(684), Some(ChargeLevel::High))), ["M110 High Charge"]);
    }

    #[test]
    fn cards_narrow_to_one_ballistic_choice() {
        let d = AmmoData::from_json(DATA).expect("json");
        // "M107 High..." at High: HE and VT, which fly alike here.
        let c = d.card_candidates("155mm M284", "MI07High...", Some(684), Some(ChargeLevel::High));
        assert_eq!(c.len(), 2);
        assert!(same_ballistics(&c));
        // "M110" at High: the smoke shell only.
        assert_eq!(d.card_candidates("155mm M284", "M110", Some(684), Some(ChargeLevel::High))[0].kind, "SMOKE");
        // PzH 2000: DM702A1 without charges is the SMArt shell, with charges the smoke shell.
        assert_eq!(d.card_candidates("155mm L62", "DM702A1", Some(1015), None)[0].kind, "Top Attack Shell");
        assert_eq!(d.card_candidates("155mm L62", "DM702A1", Some(1015), Some(ChargeLevel::High))[0].kind, "SMOKE");
        // Misread glyphs: the closest name wins.
        assert_eq!(d.card_candidates("155mm M284", "M1I0", Some(684), Some(ChargeLevel::High))[0].kind, "SMOKE");
        assert_eq!(velocity_in("684 m s"), Some(684));
        let he = &d.shells("155mm M284")[0];
        let family: Vec<&str> = d.charge_family("155mm M284", he).iter().map(|s| s.name.as_str()).collect();
        assert_eq!(family, ["M107 Low Charge", "M107 High Charge"]);
        let smart = &d.shells("155mm L62")[0];
        assert_eq!(d.charge_family("155mm L62", smart).len(), 1);
        assert_eq!(velocity_in("1O1S m/s"), Some(1015));
    }
}
