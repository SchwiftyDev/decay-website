import assert from "node:assert/strict";
import test from "node:test";

import { createWatch } from "../src/index.js";

const HOUR = 3_600_000;
const NOW = Date.parse("2026-11-30T12:00:00Z");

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
      const now = NOW;
      return {
        objects: [...store.keys()]
          .filter((key) => key.startsWith(prefix))
          .map((key) => ({ key, uploaded: new Date(now - 2 * HOUR).toISOString() })),
      };
    },
  };
}

function watch(options = {}) {
  return createWatch({
    bucket: bucketOf({ "postgres/decay-20261130-100000.dump.gpg": "ciphertext" }),
    origin: "https://origin.example",
    now: () => NOW,
    fetchOrigin: async () => new Response('{"status":"ok"}', { status: 200 }),
    ...options,
  });
}

test("an answering origin and a two-hour-old dump is ok", async () => {
  const state = await watch().scheduled();
  assert.equal(state.origin.ok, true);
  assert.equal(state.backup.ok, true);
  assert.equal(state.ok, true);
  assert.equal(state.backup.age_hours, 2);
  assert.equal(state.origin.failures, 0);
});

test("a 502 from the tunnel is down, not a status code to pass through", async () => {
  const state = await watch({ fetchOrigin: async () => new Response("bad gateway", { status: 502 }) }).scheduled();
  assert.equal(state.origin.ok, false);
  assert.equal(state.origin.status, 502);
  assert.equal(state.ok, false);
});

test("a thrown fetch is down rather than an exception that loses the record", async () => {
  const state = await watch({ fetchOrigin: async () => { throw new Error("tunnel down"); } }).scheduled();
  assert.equal(state.origin.ok, false);
  assert.equal(state.origin.status, 0);
  assert.match(state.origin.error, /tunnel down/);
});

test("a stale dump is not ok even while the origin answers", async () => {
  const backups = bucketOf({});
  backups.list = async () => ({
    objects: [{ key: "postgres/old.dump.gpg", uploaded: new Date(NOW - 40 * HOUR).toISOString() }],
  });
  const state = await watch({ backups }).scheduled();
  assert.equal(state.origin.ok, true);
  assert.equal(state.backup.ok, false);
  assert.equal(state.backup.age_hours, 40);
  assert.equal(state.ok, false, "an old backup is the failure the site cannot see by itself");
});

test("the dump is read from the backup bucket, not the page bucket", async () => {
  // The first deploy bound `decay-public` for both and reported "no backup has ever been taken"
  // while `postgres/decay-....dump.gpg` sat in `decay-backups`.
  const state = await watch({ bucket: bucketOf({}), backups: bucketOf({}) }).scheduled();
  assert.equal(state.backup.key, null);
  assert.equal(state.backup.ok, false);
});

test("no dump at all is not ok and says so", async () => {
  const state = await watch({ backups: bucketOf({}) }).scheduled();
  assert.equal(state.backup.key, null);
  assert.equal(state.backup.ok, false);
  assert.equal(state.ok, false);
});

test("the check is written where the page reads it, and the page reports it", async () => {
  const worker = watch();
  await worker.scheduled();
  const response = await worker.fetch(new Request("https://d8.ie/status"));
  assert.equal(response.status, 200);
  const html = await response.text();
  assert.match(html, /Decay status: ok/);
  assert.match(html, /postgres\/decay-20261130-100000\.dump\.gpg/);

  const failed = await watch({ fetchOrigin: async () => new Response("bad gateway", { status: 502 }) });
  await failed.scheduled();
  const page = await (await failed.fetch(new Request("https://d8.ie/status"))).text();
  assert.match(page, /Decay status: attention/);
  assert.match(page, /DOWN/);
});

test("failures accumulate so a page can say how long it has been down", async () => {
  const bucket = bucketOf({ "postgres/a.dump.gpg": "x" });
  const worker = watch({ bucket, fetchOrigin: async () => new Response("bad gateway", { status: 502 }) });
  await worker.scheduled();
  await worker.scheduled();
  const state = await worker.scheduled();
  assert.equal(state.origin.failures, 3);
});

test("/run refuses without the key and refreshes with it", async () => {
  const bucket = bucketOf({ "postgres/a.dump.gpg": "x" });
  const worker = watch({ bucket, runKey: "secret" });
  assert.equal((await worker.fetch(new Request("https://d8.ie/run"))).status, 404);
  assert.equal(
    (await worker.fetch(new Request("https://d8.ie/run", { headers: { "x-decay-run": "wrong" } }))).status,
    404,
  );
  const ok = await worker.fetch(new Request("https://d8.ie/run", { headers: { "x-decay-run": "secret" } }));
  assert.equal(ok.status, 200);
  assert.equal(JSON.parse(bucket.store.get("health/latest.json")).ok, true);
});
