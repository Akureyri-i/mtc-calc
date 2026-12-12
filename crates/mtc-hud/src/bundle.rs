//! The files the release program carries inside it (the `bundle` feature): whatever the bundle
//! folder (`MTC_BUNDLE_DIR`) holds of the game's fonts and the wiki's ammunition data and weapon
//! table (plus any optional map cache files). Entries suffixed `.z` hold zlib-compressed bytes and
//! are decompressed to the unsuffixed path. On start they are written where the program would
//! otherwise download them: general files only when missing, while published maps merge against
//! any existing `world-manifest.json` per map so newer online caches are kept and older offline
//! caches upgrade cleanly without manifest/file mismatches.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/bundle.rs"));

const WORLD_MANIFEST_REL: &str = "maps/world-manifest.json";

/// Where the bundled fonts are written (`%LOCALAPPDATA%\MTC Calculator\fonts`).
pub fn font_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("MTC Calculator").join("fonts"))
}

fn decode_entry<'a>(data: &'a [u8], compressed: bool) -> std::io::Result<std::borrow::Cow<'a, [u8]>> {
    if !compressed {
        return Ok(std::borrow::Cow::Borrowed(data));
    }
    let mut buf = Vec::new();
    flate2::read::ZlibDecoder::new(data).read_to_end(&mut buf)?;
    Ok(std::borrow::Cow::Owned(buf))
}

fn write_atomic(dest: &Path, payload: &[u8]) -> std::io::Result<usize> {
    std::fs::create_dir_all(dest.parent().expect("file in a folder"))?;
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".bundle.part");
    let partial = dest.with_file_name(name);
    std::fs::write(&partial, payload)?;
    std::fs::rename(&partial, dest)?;
    Ok(payload.len())
}

/// Writes one bundled entry to `dest`, decompressing zlib when `compressed` is true.
fn write_entry(dest: &Path, data: &[u8], compressed: bool, overwrite_if_changed: bool) -> std::io::Result<usize> {
    if !overwrite_if_changed && dest.is_file() {
        return Ok(0);
    }
    let payload = decode_entry(data, compressed)?;
    if overwrite_if_changed && std::fs::read(dest).ok().as_deref() == Some(payload.as_ref()) {
        return Ok(0);
    }
    write_atomic(dest, payload.as_ref())
}

fn map_version(entry: &serde_json::Value) -> u64 {
    entry
        .get("place_version")
        .or_else(|| entry.get("version"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
}

/// True when `disk_entry` is at least as new as `bundled_entry` and every file present in
/// `bundled_entry` is listed in `disk_entry` and exists on disk with the expected byte size.
fn disk_map_intact(maps_dir: &Path, slug: &str, disk_entry: &serde_json::Value, bundled_entry: &serde_json::Value) -> bool {
    if map_version(disk_entry) < map_version(bundled_entry) {
        return false;
    }
    let Some(bundled_files) = bundled_entry.get("files").and_then(serde_json::Value::as_object) else {
        return true;
    };
    let Some(disk_files) = disk_entry.get("files").and_then(serde_json::Value::as_object) else {
        return false;
    };
    bundled_files.keys().all(|fname| {
        let Some(expected_bytes) = disk_files.get(fname).and_then(|f| f.get("bytes")).and_then(serde_json::Value::as_u64) else {
            return false;
        };
        std::fs::metadata(maps_dir.join(slug).join(fname)).is_ok_and(|m| m.is_file() && m.len() == expected_bytes)
    })
}

fn unpack_into(entries: &[(&str, &[u8])], maps_dir: &Path, data_dir: &Path, fonts_dir: Option<&Path>) -> (usize, usize) {
    let mut written = 0usize;
    let mut bytes = 0usize;

    // Decode any bundled world manifest first so we know which maps should be adopted or preserved.
    let bundled_manifest: Option<serde_json::Value> = entries.iter().find_map(|(relative, data)| {
        let (target_rel, compressed) = match relative.strip_suffix(".z") {
            Some(stripped) => (stripped, true),
            None => (*relative, false),
        };
        if target_rel != WORLD_MANIFEST_REL {
            return None;
        }
        let raw = match decode_entry(data, compressed) {
            Ok(raw) => raw,
            Err(e) => {
                log::warn!("Bundled manifest {relative} could not be decoded: {e}");
                return None;
            }
        };
        match serde_json::from_slice(&raw) {
            Ok(v) => Some(v),
            Err(e) => {
                log::warn!("Bundled manifest {relative} could not be parsed: {e}");
                None
            }
        }
    });

    let disk_manifest_path = maps_dir.join("world-manifest.json");
    let disk_manifest: Option<serde_json::Value> = std::fs::read(&disk_manifest_path).ok().and_then(|raw| serde_json::from_slice(&raw).ok());

    let mut bundled_slugs: HashSet<String> = HashSet::new();
    let mut adopt_slugs: HashSet<String> = HashSet::new();
    let mut disk_entries: HashMap<String, serde_json::Value> = HashMap::new();
    if let Some(maps) = disk_manifest.as_ref().and_then(|m| m.get("maps")).and_then(serde_json::Value::as_object) {
        for (slug, entry) in maps {
            disk_entries.insert(slug.clone(), entry.clone());
        }
    }
    if let Some(maps) = bundled_manifest.as_ref().and_then(|m| m.get("maps")).and_then(serde_json::Value::as_object) {
        for (slug, b_entry) in maps {
            bundled_slugs.insert(slug.clone());
            let keep_disk = disk_entries.get(slug).is_some_and(|d_entry| disk_map_intact(maps_dir, slug, d_entry, b_entry));
            if !keep_disk {
                adopt_slugs.insert(slug.clone());
            }
        }
    }

    let mut failed_slugs: HashSet<String> = HashSet::new();
    for (relative, data) in entries {
        let (target_rel, compressed) = match relative.strip_suffix(".z") {
            Some(stripped) => (stripped, true),
            None => (*relative, false),
        };
        if target_rel == WORLD_MANIFEST_REL {
            continue;
        }
        let (path, slug_opt, overwrite) = if let Some(rest) = target_rel.strip_prefix("maps/") {
            let slug = rest.split('/').next().filter(|s| bundled_slugs.contains(*s));
            if let Some(slug) = slug {
                if !adopt_slugs.contains(slug) {
                    continue;
                }
                (maps_dir.join(rest), Some(slug.to_owned()), true)
            } else {
                (maps_dir.join(rest), None, false)
            }
        } else if let Some(rest) = target_rel.strip_prefix("data/") {
            (data_dir.join(rest), None, false)
        } else if let Some(rest) = target_rel.strip_prefix("fonts/") {
            let Some(dir) = fonts_dir else { continue };
            (dir.join(rest), None, false)
        } else {
            continue;
        };
        match write_entry(&path, data, compressed, overwrite) {
            Ok(0) => {}
            Ok(n) => {
                written += 1;
                bytes += n;
            }
            Err(e) => {
                log::warn!("Bundled file {relative} could not be written to {}: {e}", path.display());
                if let Some(slug) = slug_opt {
                    failed_slugs.insert(slug);
                }
            }
        }
    }

    if let Some(mut merged) = bundled_manifest {
        let mut merged_maps = serde_json::Map::new();
        for (slug, entry) in &disk_entries {
            merged_maps.insert(slug.clone(), entry.clone());
        }
        if let Some(b_maps) = merged.get("maps").and_then(serde_json::Value::as_object) {
            for (slug, entry) in b_maps {
                if adopt_slugs.contains(slug) && !failed_slugs.contains(slug) {
                    merged_maps.insert(slug.clone(), entry.clone());
                }
            }
        }
        if let Some(obj) = merged.as_object_mut() {
            obj.insert("maps".to_owned(), serde_json::Value::Object(merged_maps));
        }
        if disk_manifest.as_ref() != Some(&merged) {
            match serde_json::to_vec_pretty(&merged).map_err(std::io::Error::other).and_then(|raw| write_atomic(&disk_manifest_path, &raw)) {
                Ok(n) => {
                    written += 1;
                    bytes += n;
                }
                Err(e) => log::warn!("Bundled manifest could not be written to {}: {e}", disk_manifest_path.display()),
            }
        }
    }

    (written, bytes)
}

/// Writes every bundled file the cache lacks and merges bundled map manifests; logs what it wrote.
pub fn unpack() {
    if FILES.is_empty() {
        return;
    }
    let started = std::time::Instant::now();
    let (written, bytes) = unpack_into(FILES, &mtc_maps::cache_dir(), &mtc_ammo::fetch::cache_dir(), font_dir().as_deref());
    if written > 0 {
        log::info!("Bundled data and fonts: {written} files written ({:.0} MB, {:.1} s)", bytes as f64 / 1e6, started.elapsed().as_secs_f64());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    fn compress(raw: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
        enc.write_all(raw).unwrap();
        enc.finish().unwrap()
    }

    fn manifest_json(maps: &[(&str, u64, &str, usize)]) -> Vec<u8> {
        let mut map_obj = serde_json::Map::new();
        for &(slug, ver, sha, len) in maps {
            map_obj.insert(
                slug.to_owned(),
                serde_json::json!({
                    "place_version": ver,
                    "files": {
                        "world.bin": { "bytes": len, "sha256": sha, "blocks": [sha] }
                    }
                }),
            );
        }
        serde_json::to_vec(&serde_json::json!({ "version": 1, "block_bytes": 262144, "maps": map_obj })).unwrap()
    }

    #[test]
    fn write_entry_decompresses_and_skips_existing_when_not_overwriting() {
        let root = std::env::temp_dir().join(format!("mtc-bundle-test-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let raw = b"heightmap bytes ".repeat(64);
        let zipped = compress(&raw);

        let dest = root.join("dustbowl2").join("heightmap.png");
        assert_eq!(write_entry(&dest, &zipped, true, false).unwrap(), raw.len());
        assert_eq!(std::fs::read(&dest).unwrap(), raw);
        assert_eq!(write_entry(&dest, b"ignored", false, false).unwrap(), 0);
        assert_eq!(std::fs::read(&dest).unwrap(), raw);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unpack_merges_manifests_without_rollback_and_upgrades_older_maps() {
        let root = std::env::temp_dir().join(format!("mtc-bundle-test-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let maps_dir = root.join("maps");
        let data_dir = root.join("data");
        let fonts_dir = root.join("fonts");

        // Fresh unpack writes bundled map + manifest.
        let v1_bytes = b"map-v1-data";
        let v1_z = compress(v1_bytes);
        let m1 = manifest_json(&[("alpha", 10, "sha_a10", v1_bytes.len())]);
        let entries_v1: Vec<(&str, &[u8])> = vec![
            ("maps/world-manifest.json", &m1),
            ("maps/alpha/world.bin.z", &v1_z),
        ];
        let (written, _) = unpack_into(&entries_v1, &maps_dir, &data_dir, Some(&fonts_dir));
        assert_eq!(written, 2);
        assert_eq!(std::fs::read(maps_dir.join("alpha/world.bin")).unwrap(), v1_bytes);

        // Repeat launch is a no-op.
        let (written, _) = unpack_into(&entries_v1, &maps_dir, &data_dir, Some(&fonts_dir));
        assert_eq!(written, 0);

        // Online update puts a newer version of alpha (20) and an extra server map beta (5) on disk.
        let v20_bytes = b"map-v20-online-data";
        let beta_bytes = b"beta-online";
        std::fs::create_dir_all(maps_dir.join("beta")).unwrap();
        std::fs::write(maps_dir.join("alpha/world.bin"), v20_bytes).unwrap();
        std::fs::write(maps_dir.join("beta/world.bin"), beta_bytes).unwrap();
        let disk_m = manifest_json(&[
            ("alpha", 20, "sha_a20", v20_bytes.len()),
            ("beta", 5, "sha_b5", beta_bytes.len()),
        ]);
        std::fs::write(maps_dir.join("world-manifest.json"), &disk_m).unwrap();

        // Running the older v10 bundle must NOT roll back alpha or drop beta.
        let (written, _) = unpack_into(&entries_v1, &maps_dir, &data_dir, Some(&fonts_dir));
        assert_eq!(written, 0);
        assert_eq!(std::fs::read(maps_dir.join("alpha/world.bin")).unwrap(), v20_bytes);
        let after: serde_json::Value = serde_json::from_slice(&std::fs::read(maps_dir.join("world-manifest.json")).unwrap()).unwrap();
        assert_eq!(after["maps"]["alpha"]["place_version"], 20);
        assert_eq!(after["maps"]["beta"]["place_version"], 5);

        // Running a newer bundle (alpha v30 + new map gamma v1) upgrades alpha's file AND manifest while keeping beta.
        let v30_bytes = b"map-v30-offline-upgrade";
        let v30_z = compress(v30_bytes);
        let gamma_bytes = b"gamma-v1";
        let gamma_z = compress(gamma_bytes);
        let m2 = manifest_json(&[
            ("alpha", 30, "sha_a30", v30_bytes.len()),
            ("gamma", 1, "sha_g1", gamma_bytes.len()),
        ]);
        let entries_v2: Vec<(&str, &[u8])> = vec![
            ("maps/world-manifest.json", &m2),
            ("maps/alpha/world.bin.z", &v30_z),
            ("maps/gamma/world.bin.z", &gamma_z),
        ];
        let (written, _) = unpack_into(&entries_v2, &maps_dir, &data_dir, Some(&fonts_dir));
        assert_eq!(written, 3);
        assert_eq!(std::fs::read(maps_dir.join("alpha/world.bin")).unwrap(), v30_bytes);
        assert_eq!(std::fs::read(maps_dir.join("gamma/world.bin")).unwrap(), gamma_bytes);
        let after: serde_json::Value = serde_json::from_slice(&std::fs::read(maps_dir.join("world-manifest.json")).unwrap()).unwrap();
        assert_eq!(after["maps"]["alpha"]["place_version"], 30);
        assert_eq!(after["maps"]["alpha"]["files"]["world.bin"]["sha256"], "sha_a30");
        assert_eq!(after["maps"]["beta"]["place_version"], 5);
        assert_eq!(after["maps"]["gamma"]["place_version"], 1);

        let _ = std::fs::remove_dir_all(&root);
    }
}
