// The statistics receiver: a Cloudflare Worker with a D1 database, served on its own domain
// (workers.dev is not reachable from mainland China) at https://stats.mtc-calc.dev/.
//
// POST / with newline-delimited JSON records ("kind": "shot" or "run"). Shots are stored one row
// each, runs replace their earlier copy (a run is posted every 10 minutes and at exit). Stored: the
// record and its day only. Not stored: the IP (used in memory to limit the rate), the arrival time,
// which lines came in one request, the program's checksum.
//
// Taken are the records of released builds only: a program that has been changed can count and work
// out differently what it records, and the figures would no longer be of one program. A build names
// the SHA-256 of its file (X-Program), and the table `builds` holds the released ones'. Anyone who
// builds a version's source gets the released file, byte for byte, and is taken as well. The
// versions before 0.2.4 do not name it yet and are taken by their number.
//
// Every record is checked by one rule, whatever the field (`proper`). The shots stored in a day and
// the database's size are capped, so that a fault cannot fill it. A daily cron deletes rows older than
// 12 months.
//
//   wrangler d1 execute mtc-stats --file tools/diag/schema.sql
//   wrangler deploy tools/diag/worker.js   (binding: DB = mtc-stats; cron: daily)

const MAX_BODY = 256 * 1024;
const MAX_LINE = 16 * 1024;
const MAX_LINES = 500;
const PER_MINUTE = 20;
const KEEP_DAYS = 365;

// Released versions that do not name their checksum.
const UNNAMED = new Set(["0.1.0", "0.1.1", "0.1.2", "0.1.4", "0.1.5", "0.1.6", "0.1.7", "0.1.8", "0.2.0", "0.2.1", "0.2.2", "0.2.3"]);

// The records' fields (`ShotRecord`, `RunRecord` and `CaptureFailureRecord` in
// crates/mtc-hud/src/diag.rs): a new one is added here before a version that sends it.
const FIELDS = {
  shot: new Set(
    ("kind v run app day map weapon shell charge shell_source charge_by_hand slot ballistic_candidates launch barrel gun_seat frame_ms " +
      "elevation azimuth sure gun gun_view gun_px_per_m predicted predicted_m predicted_s x x_px_per_m along_m across_m late_s recorded " +
      "outcome n fired_s elevation_moved azimuth_moved seat_changes driver_entries gun_updates gun_moved_m solution_gun_off_m gun_age " +
      "target aim_elevation aim_azimuth arc path objects_m path_m world lands_on may_kind may_gap_m swarm").split(" "),
  ),
  run: new Set(
    ("kind v run app day windows gpu cpu_threads minutes configs cpu_mean cpu_p95 cpu_parts working_set_max_mb heap_max_mb memory_at_peak " +
      "game_frame_ms_median latency_ms_median readout readout_by_map readout_decodes weapons unknown_weapon_labels maps loads shots " +
      "seat_reads seat_own_found manual_picks settings panics bundled_maps downloads capture").split(" "),
  ),
};
// Four times and more of what the 100,000 records of the first month held at most, but for a text's
// length (109 characters).
const MAX_TEXT = 200;
const MAX_ITEMS = 2000;
const MAX_DEPTH = 12;
// Days a record may wait on a player's PC before it is sent, and ahead by the PC's clock.
const DAYS_BACK = 60;
const DAYS_AHEAD = 1;
// Five times the busiest day so far, and most of the 500 MB a database may hold.
const DAY_SHOTS = 20000;
const MAX_DATABASE = 400e6;

const seen = new Map(); // ip -> [minute, count], this isolate only
const known = new Map(); // checksum -> [released, looked up at], this isolate only
let room = [true, 0]; // whether there is room for more today, looked up at

function limited(ip) {
  const minute = Math.floor(Date.now() / 60000);
  const [m, n] = seen.get(ip) || [minute, 0];
  const count = m === minute ? n + 1 : 1;
  seen.set(ip, [minute, count]);
  if (seen.size > 10000) seen.clear();
  return count > PER_MINUTE;
}

/** Whether `program` is the checksum of a released build. */
async function released(program, env) {
  if (!/^[0-9a-f]{64}$/.test(program)) return false;
  const [answer, at] = known.get(program) || [false, 0];
  // A build is entered shortly before it is released: a "no" is asked again soon.
  if (Date.now() - at < (answer ? 3600e3 : 60e3)) return answer;
  const found = (await env.DB.prepare("SELECT 1 AS yes FROM builds WHERE sha256 = ?").bind(program).first()) !== null;
  if (known.size > 1000) known.clear();
  known.set(program, [found, Date.now()]);
  return found;
}

/**
 * Whether the shots stored today and the database are under their caps (looked up once a minute).
 * Counted is every shot stored since the first of today's, whatever day it is of: records that
 * waited on a PC, or a fault sending old ones, fill the database as well. (When a record arrived is
 * not stored, so this is the measure there is.) What is refused is sent again by the program later.
 */
async function hasRoom(env) {
  if (Date.now() - room[1] < 60e3) return room[0];
  const today = new Date().toISOString().slice(0, 10);
  const { results, meta } = await env.DB.prepare("SELECT MIN(id) AS first, MAX(id) AS last FROM shots WHERE day = ?").bind(today).all();
  const { first, last } = results[0];
  room = [(first === null || last - first < DAY_SHOTS) && !(meta.size_after > MAX_DATABASE), Date.now()];
  return room[0];
}

/** Plain JSON of reasonable size: short texts without control or unassigned characters, short lists. */
function proper(value, depth = 0) {
  if (typeof value === "string") return value.length <= MAX_TEXT && !/\p{C}/u.test(value);
  if (typeof value !== "object" || value === null) return true;
  if (depth === MAX_DEPTH) return false;
  const entries = Object.entries(value);
  return entries.length <= MAX_ITEMS && entries.every(([key, v]) => proper(key) && proper(v, depth + 1));
}

function valid(record, official) {
  if (typeof record !== "object" || record === null || Array.isArray(record)) return false;
  const fields = Object.hasOwn(FIELDS, record.kind) && FIELDS[record.kind];
  if (!fields || !Object.keys(record).every((key) => fields.has(key))) return false;
  if (!Number.isInteger(record.v) || record.v < 1 || record.v > 1000) return false;
  if (typeof record.run !== "string" || !/^[0-9a-f]{16}$/.test(record.run)) return false;
  if (typeof record.app !== "string" || !(official || UNNAMED.has(record.app))) return false;
  if (typeof record.day !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(record.day)) return false;
  const days = (Date.parse(record.day) - Date.now()) / 86400e3;
  return days > -DAYS_BACK && days < DAYS_AHEAD && proper(record);
}

export default {
  async fetch(request, env) {
    if (request.method !== "POST") return new Response("POST statistics here", { status: 405 });
    const ip = request.headers.get("CF-Connecting-IP") || "";
    if (limited(ip)) return new Response("too many", { status: 429 });
    const program = request.headers.get("X-Program");
    const official = program !== null && (await released(program, env));
    if (program !== null && !official) return new Response("not a released build", { status: 403 });
    if (!(await hasRoom(env))) return new Response("full for now", { status: 503 });
    const body = await request.text();
    if (body.length > MAX_BODY) return new Response("too large", { status: 413 });
    const lines = body.split("\n").filter((l) => l.trim().length > 0).slice(0, MAX_LINES);
    const statements = [];
    for (const line of lines) {
      if (line.length > MAX_LINE) continue;
      let record;
      try {
        record = JSON.parse(line);
      } catch {
        continue;
      }
      if (!valid(record, official)) continue;
      if (record.kind === "shot") {
        statements.push(env.DB.prepare("INSERT INTO shots (day, v, record) VALUES (?, ?, ?)").bind(record.day, record.v, line));
      } else {
        statements.push(env.DB.prepare("INSERT INTO runs (run, day, v, record) VALUES (?, ?, ?, ?) ON CONFLICT(run) DO UPDATE SET record = excluded.record").bind(record.run, record.day, record.v, line));
      }
    }
    if (statements.length > 0) await env.DB.batch(statements);
    return new Response(null, { status: 204 });
  },

  async scheduled(event, env) {
    const cutoff = new Date(Date.now() - KEEP_DAYS * 86400000).toISOString().slice(0, 10);
    await env.DB.batch([env.DB.prepare("DELETE FROM shots WHERE day < ?").bind(cutoff), env.DB.prepare("DELETE FROM runs WHERE day < ?").bind(cutoff)]);
  },
};
