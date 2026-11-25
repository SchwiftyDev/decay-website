// Worker tests: node --test (Node 22 has fetch, Request, Response and WebCrypto).
//
// These run against an in-memory bucket, so the promises P2 makes - a map hit serves the object it names, an
// unknown path serves the fallback, the map is read once per minute, a dynamic path is proxied with a signature
// - are checks rather than claims.

import test from "node:test";
import assert from "node:assert/strict";
import { createHash, createHmac } from "node:crypto";

import { createRouter } from "../src/index.js";

function bucketOf(objects) {
  const reads = [];
  return {
    reads,
    async get(key) {
      reads.push(key);
      const body = objects[key];
      return body === undefined ? null : { body, text: async () => body };
    },
  };
}

const manifest = {
  version: 1,
  capture: "fallback",
  fallback: { path: "/*", object: "site/404/hash.html", status: 404, cache: "no-store" },
  pages: [
    { path: "/about/", object: "site/about/hash.html", status: 200, cache: "public, max-age=60" },
  ],
};

function router(bucket, extra = {}) {
  return createRouter({
    bucket,
    fetchOrigin: async (request) => new Response("origin:" + new URL(request.url).pathname),
    ...extra,
  });
}

test("a map hit serves the object the map names", async () => {
  const bucket = bucketOf({
    "site/manifest.json": JSON.stringify(manifest),
    "site/about/hash.html": "<html>about</html>",
  });
  const response = await router(bucket).fetch(new Request("https://d8.ie/about/"));
  assert.equal(response.status, 200);
  assert.equal(await response.text(), "<html>about</html>");
  assert.equal(response.headers.get("content-type"), "text/html; charset=utf-8");
  assert.equal(response.headers.get("cache-control"), "public, max-age=60");
});

test("a path without the trailing slash finds the same page", async () => {
  const bucket = bucketOf({
    "site/manifest.json": JSON.stringify(manifest),
    "site/about/hash.html": "<html>about</html>",
  });
  const response = await router(bucket).fetch(new Request("https://d8.ie/about"));
  assert.equal(response.status, 200);
  assert.equal(await response.text(), "<html>about</html>");
});

test("an unknown path serves the fallback shell, never a 500", async () => {
  const bucket = bucketOf({
    "site/manifest.json": JSON.stringify(manifest),
    "site/404/hash.html": "<html>missing</html>",
  });
  const response = await router(bucket).fetch(new Request("https://d8.ie/nope/"));
  assert.equal(response.status, 404);
  assert.equal(await response.text(), "<html>missing</html>");
  assert.equal(response.headers.get("cache-control"), "no-store");
});

test("a missing map is the fallback, not a crash", async () => {
  const response = await router(bucketOf({})).fetch(new Request("https://d8.ie/about/"));
  assert.equal(response.status, 404);
});

test("the map is read once inside its minute and re-read after it", async () => {
  let clock = 0;
  const bucket = bucketOf({
    "site/manifest.json": JSON.stringify(manifest),
    "site/about/hash.html": "<html>about</html>",
  });
  const worker = router(bucket, { now: () => clock });
  await worker.fetch(new Request("https://d8.ie/about/"));
  await worker.fetch(new Request("https://d8.ie/about/"));
  assert.equal(bucket.reads.filter((key) => key === "site/manifest.json").length, 1);
  clock = 60_000;
  await worker.fetch(new Request("https://d8.ie/about/"));
  assert.equal(bucket.reads.filter((key) => key === "site/manifest.json").length, 2);
});

test("a dynamic path is proxied and signed when a secret exists", async () => {
  let seen = null;
  const worker = router(bucketOf({}), {
    origin: "https://origin.example",
    originSecret: "test-secret",
    fetchOrigin: async (request) => {
      seen = request;
      return new Response("ok");
    },
  });
  const response = await worker.fetch(new Request("https://d8.ie/login?next=/home"));
  assert.equal(await response.text(), "ok");
  assert.equal(new URL(seen.url).host, "origin.example");
  assert.equal(new URL(seen.url).search, "?next=/home");
  assert.match(seen.headers.get("x-decay-edge"), /^[0-9a-f]{64}$/);
  assert.match(seen.headers.get("x-decay-edge-ts"), /^\d+$/);
});

test("the edge signature is HMAC-SHA256 over the decoded key and the four fields", async () => {
  // The same 32 bytes key the Rust `EdgeSigner` from crates/decay-web/src/http/edge.rs.
  const secret = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
  let seen = null;
  const worker = router(bucketOf({}), {
    origin: "https://origin.example",
    originSecret: secret,
    now: () => 1_795_219_200_000,
    fetchOrigin: async (request) => {
      seen = request;
      return new Response("ok");
    },
  });
  await worker.fetch(new Request("https://d8.ie/login"));
  const digest = createHash("sha256").update("").digest("hex");
  const expected = createHmac("sha256", Buffer.from(secret, "base64url"))
    .update(`GET\n/login\n${digest}\n1795219200`)
    .digest("hex");
  assert.equal(seen.headers.get("x-decay-edge-ts"), "1795219200");
  assert.equal(seen.headers.get("x-decay-edge"), expected);
});

test("the signature covers the body, so two bodies sign differently", async () => {
  const signatures = [];
  const worker = router(bucketOf({}), {
    origin: "https://origin.example",
    originSecret: "test-secret",
    fetchOrigin: async (request) => {
      signatures.push(request.headers.get("x-decay-edge"));
      return new Response("ok");
    },
  });
  await worker.fetch(
    new Request("https://d8.ie/signup", { method: "POST", body: "name=moon" }),
  );
  await worker.fetch(
    new Request("https://d8.ie/signup", { method: "POST", body: "name=admin" }),
  );
  assert.equal(signatures.length, 2);
  assert.notEqual(signatures[0], signatures[1]);
});

test("the discord sign-in routes are proxied, not served from the map", async () => {
  const seen = [];
  const worker = router(bucketOf({}), {
    origin: "https://origin.example",
    originSecret: "test-secret",
    fetchOrigin: async (request) => {
      seen.push(new URL(request.url).pathname);
      return new Response("ok");
    },
  });
  await worker.fetch(new Request("https://d8.ie/auth/discord/start"));
  await worker.fetch(new Request("https://d8.ie/auth/discord/callback?code=x&state=y"));
  await worker.fetch(new Request("https://d8.ie/settings"));
  await worker.fetch(new Request("https://d8.ie/settings/account"));
  assert.deepEqual(seen, [
    "/auth/discord/start",
    "/auth/discord/callback",
    "/settings",
    "/settings/account",
  ]);
});

test("a page prefix never claims a word that merely starts the same", async () => {
  const seen = [];
  const worker = router(bucketOf({}), {
    origin: "https://origin.example",
    originSecret: "test-secret",
    fetchOrigin: async (request) => {
      seen.push(new URL(request.url).pathname);
      return new Response("ok");
    },
  });
  const status = async (path) => (await worker.fetch(new Request("https://d8.ie" + path))).status;
  assert.equal(await status("/homebrew"), 404);
  assert.equal(await status("/loginfo"), 404);
  assert.equal(await status("/catalogue"), 404);
  assert.deepEqual(seen, []);
  await status("/home/preferences");
  await status("/friends/requests");
  assert.deepEqual(seen, ["/home/preferences", "/friends/requests"]);
});

test("the root is one page, not a prefix over every path", async () => {
  const worker = router(bucketOf({}), { origin: "https://origin.example" });
  // Without this, `/` as a plain prefix matches every path and the whole static tree stops answering.
  const response = await worker.fetch(new Request("https://d8.ie/about"));
  assert.equal(response.status, 404);
});

test("a dynamic path without a configured origin is refused rather than served by the map", async () => {
  const response = await router(bucketOf({})).fetch(new Request("https://d8.ie/v1/me"));
  assert.equal(response.status, 404);
});

test("the www host redirects to the apex, path and query intact", async () => {
  const worker = router(bucketOf({}));
  const response = await worker.fetch(
    new Request("http://www.d8.ie/home/?tab=friends", { redirect: "manual" }),
  );
  assert.equal(response.status, 308);
  assert.equal(response.headers.get("location"), "https://d8.ie/home/?tab=friends");
});

test("the apex host is never redirected", async () => {
  const bucket = bucketOf({
    "site/manifest.json": JSON.stringify(manifest),
    "site/about/hash.html": "<html>about</html>",
  });
  const response = await router(bucket).fetch(new Request("https://d8.ie/about/"));
  assert.equal(response.status, 200);
});

test("a manifest from a future version is refused by its version", async () => {
  const bucket = bucketOf({
    "site/manifest.json": JSON.stringify({ ...manifest, version: 2 }),
    "site/404/hash.html": "<html>missing</html>",
  });
  const response = await router(bucket).fetch(new Request("https://d8.ie/about/"));
  assert.equal(response.status, 404);
  assert.equal(await response.text(), "<html>missing</html>");
});

test("the home page and the root belong to the origin, not to the map", async () => {
  const seen = [];
  const worker = router(bucketOf({}), {
    origin: "https://origin.example",
    originSecret: "test-secret",
    fetchOrigin: async (request) => {
      seen.push(new URL(request.url).pathname);
      return new Response("ok");
    },
  });
  // `/home` names this account's friends and saved assets, which no snapshot can. `/` is the origin's permanent
  // redirect to it, and it has an exact zone route, so the Worker is asked for `/` itself.
  await worker.fetch(new Request("https://d8.ie/home"));
  await worker.fetch(new Request("https://d8.ie/home/"));
  await worker.fetch(new Request("https://d8.ie/"));
  assert.deepEqual(seen, ["/home", "/home/", "/"]);
});
