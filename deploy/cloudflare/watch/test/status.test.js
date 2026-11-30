// I8's status half, in the monitor: the thresholds, the object the cron writes, and the page served from it.
//
// These are unit tests with a bucket and a probe function, because the alternative - a deployed cron and a wait - is a
// test nobody runs. What they hold the code to is the plan's sentence: three consecutive failures mark the origin down,
// two consecutive successes mark it up, the database follows readiness directly, and `/status.json` answers from the
// object rather than from the origin.
//
// They moved here from `worker/test/status.test.js` when the router's second status path was retired: the zone routes
// `d8.ie/status*` to `decay-watch`, so `status/edge.json` was written by a five-minute cron that nothing could read.

import test from "node:test";
import assert from "node:assert/strict";

import { createWatch, nextStatus } from "../src/index.js";

function bucketOf(objects = {}) {
  const store = new Map(Object.entries(objects));
  return {
    store,
    async get(key) {
      return store.has(key) ? { text: async () => store.get(key), body: store.get(key) } : null;
    },
    async put(key, value) {
      store.set(key, value);
    },
    async list({ prefix = "" } = {}) {
      return {
        objects: [...store.keys()]
          .filter((key) => key.startsWith(prefix))
          .map((key) => ({ key, uploaded: new Date(NOW).toISOString() })),
      };
    },
  };
}

const NOW = 1_800_000_000_000;
const HOUR = 3_600_000;

function dumpBucket() {
  return bucketOf({ "postgres/decay-20261130-100000.dump.gpg": "ciphertext" });
}

function watch(options = {}) {
  return createWatch({
    bucket: dumpBucket(),
    origin: "https://origin.example",
    now: () => NOW,
    fetchOrigin: async () => new Response("ok", { status: 200 }),
    ...options,
  });
}

test("three consecutive failures mark the origin down, two successes mark it up", () => {
  let status = null;
  for (let probe = 0; probe < 2; probe += 1) {
    status = nextStatus(status, { live: false, ready: false }, NOW + probe);
    assert.equal(status.origin.state, "unknown");
  }
  status = nextStatus(status, { live: false, ready: false }, NOW + 2);
  assert.equal(status.origin.state, "down");
  assert.equal(status.failures, 3);

  status = nextStatus(status, { live: true, ready: true }, NOW + 3);
  assert.equal(status.origin.state, "down");
  assert.equal(status.successes, 1);
  status = nextStatus(status, { live: true, ready: true }, NOW + 4);
  assert.equal(status.origin.state, "up");
  assert.equal(status.database.state, "up");
  assert.equal(status.failures, 0);
});

test("a database that does not answer is reported while the origin stays up", async () => {
  const answers = { "/healthz": 200, "/readyz": 503 };
  const state = await watch({
    fetchOrigin: async (url) => new Response("x", { status: answers[new URL(url).pathname] ?? 502 }),
  }).scheduled();
  assert.equal(state.origin.ok, true);
  assert.equal(state.database.state, "down");
  assert.equal(state.ok, false, "a database that is down is not a healthy site");
});

test("the cron writes health/latest.json, and /status.json serves it without asking the origin", async () => {
  let asked = 0;
  const bucket = dumpBucket();
  const monitor = watch({
    bucket,
    fetchOrigin: async () => {
      asked += 1;
      return new Response("ok", { status: 200 });
    },
  });
  // Two runs, because one successful probe is a streak of one: the plan's threshold is two, and the first run has to
  // leave the answer where it was.
  const first = await monitor.scheduled();
  assert.equal(first.origin.state, "unknown");
  const second = await monitor.scheduled();
  assert.equal(second.origin.state, "up");
  assert.ok(bucket.store.has("health/latest.json"), "the cron wrote the object");

  const before = asked;
  const served = await monitor.fetch(new Request("https://d8.ie/status.json"));
  assert.equal(served.status, 200);
  assert.equal(served.headers.get("content-type"), "application/json; charset=utf-8");
  assert.equal(served.headers.get("cache-control"), "no-store");
  const body = JSON.parse(await served.text());
  assert.equal(body.origin.state, "up");
  assert.equal(body.database.state, "up");
  assert.equal(asked, before, "the page read the object; it did not probe the origin");
});

test("the status page names the origin, the database and the backup", async () => {
  const monitor = watch();
  await monitor.scheduled();
  await monitor.scheduled();
  const response = await monitor.fetch(new Request("https://d8.ie/status"));
  assert.equal(response.status, 200);
  const page = await response.text();
  assert.match(page, /Decay status: ok/);
  assert.match(page, /<dt>Origin<\/dt>/);
  assert.match(page, /<dt>Database<\/dt>/);
  assert.match(page, /<dt>Newest backup<\/dt>/);
  assert.match(page, /state up/);
  assert.match(page, /five-minute cadence/);
});

test("a probe that throws counts as a failure rather than as a status the cron forgot", async () => {
  const bucket = dumpBucket();
  const monitor = watch({
    bucket,
    fetchOrigin: async () => {
      throw new Error("tunnel is gone");
    },
  });
  for (let attempt = 0; attempt < 3; attempt += 1) {
    await monitor.scheduled();
  }
  const state = JSON.parse(bucket.store.get("health/latest.json"));
  assert.equal(state.origin.state, "down");
  assert.equal(state.ok, false);
});

test("/run is a 404 without the key and a fresh check with it", async () => {
  const monitor = watch({ runKey: "secret" });
  const refused = await monitor.fetch(new Request("https://d8.ie/run"));
  assert.equal(refused.status, 404);

  const accepted = await monitor.fetch(
    new Request("https://d8.ie/run", { headers: { "x-decay-run": "secret" } }),
  );
  assert.equal(accepted.status, 200);
  const body = JSON.parse(await accepted.text());
  assert.equal(body.checked_at, new Date(NOW).toISOString());
});

test("an old backup is not ok even while both probes answer", async () => {
  const backups = bucketOf({});
  backups.list = async () => ({
    objects: [{ key: "postgres/old.dump.gpg", uploaded: new Date(NOW - 40 * HOUR).toISOString() }],
  });
  const state = await watch({ backups }).scheduled();
  assert.equal(state.origin.ok, true);
  assert.equal(state.backup.ok, false);
  assert.equal(state.backup.age_hours, 40);
  assert.equal(state.ok, false);
});
