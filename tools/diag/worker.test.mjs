// The statistics receiver's rules (`node --test tools/diag/worker.test.mjs`), with a stand-in for its
// database.
import assert from "node:assert/strict";
import { test } from "node:test";

const RELEASED = "a".repeat(64);
const shot = { kind: "shot", v: 6, run: "0123456789abcdef", app: "0.2.4", day: new Date().toISOString().slice(0, 10), map: "rohkshort", weapon: "155mm M284", elevation: 14.96, gun: [0.79, 0.31], sure: true };

/** A receiver of its own (it remembers between requests) and what it stored. */
async function receiver({ shotsToday = 0, size = 1e8 } = {}) {
  const { default: worker } = await import(`./worker.js?${Math.random()}`);
  const stored = [];
  const lookups = [];
  const statement = (sql, args = []) => ({
    bind: (...a) => statement(sql, a),
    first: async () => (lookups.push(args[0]), args[0] === RELEASED ? { yes: 1 } : null),
    all: async () => ({ results: [shotsToday ? { first: 1, last: shotsToday } : { first: null, last: null }], meta: { size_after: size } }),
    line: args.at(-1),
  });
  const env = { DB: { prepare: (sql) => statement(sql), batch: async (list) => stored.push(...list.map((s) => s.line)) } };
  const post = async (records, program) => {
    const headers = program === undefined ? {} : { "X-Program": program };
    const body = records.map((r) => (typeof r === "string" ? r : JSON.stringify(r))).join("\n");
    return (await worker.fetch(new Request("https://stats.test/", { method: "POST", body, headers }), env)).status;
  };
  return { post, stored, lookups };
}

test("a released build's records are taken, another build's are not", async () => {
  const { post, stored, lookups } = await receiver();
  assert.equal(await post([shot], RELEASED), 204);
  assert.equal(await post([shot], RELEASED), 204);
  assert.equal(stored.length, 2);
  assert.equal(lookups.length, 1, "a released build is looked up once");
  assert.equal(await post([shot], "b".repeat(64)), 403);
  assert.equal(await post([shot], ""), 403);
  assert.equal(await post([shot], "' OR 1=1 --"), 403);
  assert.equal(stored.length, 2);
});

test("versions before 0.2.4 do not name their file; later ones have to", async () => {
  const { post, stored } = await receiver();
  await post([{ ...shot, app: "0.2.3" }, shot, { ...shot, app: "0.3.0" }, { ...shot, app: "test" }]);
  assert.deepEqual(stored.map((l) => JSON.parse(l).app), ["0.2.3"]);
});

test("one rule for every field", async () => {
  const { post, stored } = await receiver();
  const day = (d) => new Date(Date.now() + d * 86400e3).toISOString().slice(0, 10);
  const nested = JSON.parse("[".repeat(20) + "]".repeat(20));
  const bad = [
    { ...shot, driver_version: "31.0.15.5222" },
    { ...shot, weapon: "x".repeat(201) },
    { ...shot, weapon: "\u0000\u001b[2J" },
    { ...shot, weapon: "\ud800" },
    { ...shot, gun: { ["y".repeat(300)]: 1 } },
    { ...shot, gun: nested },
    { ...shot, gun: Array(2001).fill(0) },
    { ...shot, day: "2999-01-01" },
    { ...shot, day: day(-90) },
    { ...shot, day: "2026-13-45" },
    { ...shot, kind: "constructor" },
    { ...shot, run: "me" },
    [shot],
    "not json",
    "null",
  ];
  assert.equal(await post(bad, RELEASED), 204);
  assert.deepEqual(stored, []);
  const good = [shot, { ...shot, day: day(-20) }, { ...shot, weapon: "152 mm 2А33 火炮" }, { ...shot, weapon: null }];
  await post([...bad, ...good], RELEASED);
  assert.equal(stored.length, good.length);
});

test("a full day and a full database take no more", async () => {
  assert.equal(await (await receiver({ shotsToday: 25000 })).post([shot], RELEASED), 503);
  assert.equal(await (await receiver({ size: 450e6 })).post([shot], RELEASED), 503);
  assert.equal(await (await receiver({ shotsToday: 4000 })).post([shot], RELEASED), 204);
});
