// R-DEGRADE's drill: the renderer's own capture, the origin actually stopped, six paths.
//
// The unit tests beside this file build their own map, which proves the branch and proves nothing about the artifact the
// site really uploads: `scripts/publish_site.py` renders `--catalogue empty`, so the deployed map is exactly what
// `fallback_pages` emits. This drill reads `DECAY_CAPTURE` - the directory that same command wrote - and asks for the
// six paths the plan names, so "`/` and `/home` have copy shells" is a statement about the artifact rather than about a
// fixture. It refuses to run without the capture rather than skipping: a drill that passes when nobody rendered
// anything is the evidence the plan forbids.

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";

import { createRouter } from "../src/index.js";

// The six: the two shells, the shapes of an account path, and the same path with a trailing slash.
const SHELLS = ["/", "/home", "/home/"];
const ACCOUNT = ["/login", "/settings", "/v1/me"];
const PATHS = [...SHELLS, ...ACCOUNT];

function bucketOf(root) {
  const keys = [];
  const walk = (directory) => {
    for (const name of readdirSync(directory)) {
      const path = join(directory, name);
      if (statSync(path).isDirectory()) {
        walk(path);
      } else {
        keys.push(relative(root, path).split(sep).join("/"));
      }
    }
  };
  walk(root);
  return {
    keys,
    async get(key) {
      if (!keys.includes(key)) return null;
      const body = readFileSync(join(root, ...key.split("/")), "utf8");
      return { body, text: async () => body };
    },
  };
}

function capture() {
  const root = process.env.DECAY_CAPTURE;
  assert.ok(
    root,
    "DECAY_CAPTURE must name the directory `decay-web render --catalogue empty --out=…` wrote",
  );
  const bucket = bucketOf(root);
  assert.ok(
    bucket.keys.includes("site/manifest.json"),
    `no site/manifest.json under ${root}: render the capture first`,
  );
  return bucket;
}

async function run(fetchOrigin) {
  const worker = createRouter({
    bucket: capture(),
    origin: "https://origin.invalid",
    originSecret: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    fetchOrigin,
  });
  const answers = new Map();
  for (const path of PATHS) {
    const response = await worker.fetch(new Request("https://d8.ie" + path));
    answers.set(path, {
      status: response.status,
      degraded: response.headers.get("x-decay-degraded"),
      retry: response.headers.get("retry-after"),
      cache: response.headers.get("cache-control"),
      body: await response.text(),
    });
  }
  return answers;
}

test("the capture carries a shell for both degradable paths", async () => {
  const bucket = capture();
  const manifest = JSON.parse(await (await bucket.get("site/manifest.json")).text());
  for (const path of ["/", "/home/"]) {
    const page = manifest.pages.find((entry) => entry.path === path);
    assert.ok(page, `the capture carries no page for ${path}, so R-DEGRADE has nothing to serve`);
    assert.equal(page.status, 200, `${path} is a shell, not an error page`);
    assert.ok(bucket.keys.includes(page.object), `${path} names an object the capture does not hold`);
  }
});

test("a dead tunnel keeps the two copy shells and answers 503 for everything account-shaped", async () => {
  const answers = await run(async () => {
    throw new Error("tunnel down");
  });
  for (const [path, answer] of answers) {
    assert.ok(
      ![502, 504].includes(answer.status) && (answer.status < 520 || answer.status > 530),
      `${path} answered ${answer.status}: Cloudflare's own error page reached the browser`,
    );
  }
  for (const path of SHELLS) {
    const answer = answers.get(path);
    assert.equal(answer.status, 200, `${path} is a copy shell, not a 503`);
    assert.equal(answer.degraded, "1", `${path} is marked degraded`);
    assert.match(answer.cache ?? "", /stale-if-error/, `${path} is cacheable as degraded`);
    assert.match(answer.body, /<main/, `${path} is a page, not a sentence`);
  }
  assert.equal(
    answers.get("/home").body,
    answers.get("/home/").body,
    "the trailing slash does not change the shell",
  );
  for (const path of ACCOUNT) {
    const answer = answers.get(path);
    assert.equal(answer.status, 503, `${path} is a 503, never a stale page`);
    assert.equal(answer.retry, "30", `${path} says when to come back`);
    assert.equal(answer.degraded, "1", `${path} is marked degraded`);
    assert.doesNotMatch(answer.body, /<main/, `${path} never renders a page`);
  }
});

test("a 530 from the tunnel is the same answer as a refused connection", async () => {
  const refused = await run(async () => {
    throw new Error("tunnel down");
  });
  const tunnel = await run(async () => new Response("error 530", { status: 530 }));
  for (const path of PATHS) {
    assert.equal(tunnel.get(path).status, refused.get(path).status, `${path}: same status`);
    assert.equal(tunnel.get(path).body, refused.get(path).body, `${path}: same sentence`);
  }
});

// Measured live: with `decayorigin` stopped, Cloudflare answers the Worker's subrequest with its own 502 page.
// The drill's first version only rejected 52x, so that page reached the browser and the drill was green.
test("a 502 from a dead tunnel is the same answer as a refused connection", async () => {
  const refused = await run(async () => {
    throw new Error("tunnel down");
  });
  const gateway = await run(
    async () => new Response("<!DOCTYPE html><title>Bad gateway</title>", { status: 502 }),
  );
  for (const path of PATHS) {
    assert.equal(gateway.get(path).status, refused.get(path).status, `${path}: same status`);
    assert.equal(gateway.get(path).body, refused.get(path).body, `${path}: same sentence`);
    assert.doesNotMatch(gateway.get(path).body, /Bad gateway/, `${path}: Cloudflare's page leaked`);
  }
});
