// The router Worker (P2).
//
// It holds no template. There is one map object in R2 (`site/manifest.json`), the renderer writes it last, and
// this Worker reads it, caches it for sixty seconds, and streams the page object the map names. A path the map
// does not name gets the fallback shell the same manifest points at. Dynamic paths (sessions, accounts, /v1) are
// proxied to the origin with a signature, and the origin refuses anything that did not come through here.
//
// Why a Worker rather than a static host (D1): a publish has to be visible within sixty seconds and a static
// host's build queue cannot promise that. The Worker holds no page and no data - it holds one pointer.

const MAP_TTL_MS = 60_000;
const HTML = "text/html; charset=utf-8";
const SIGNATURE_HEADER = "x-decay-edge";
const TIMESTAMP_HEADER = "x-decay-edge-ts";

// Paths the origin answers itself. Kept in step with `http::edge::DYNAMIC_PREFIXES`; health probes are absent
// on purpose, because the platform checks the origin directly (D4's exception).
const DYNAMIC_PREFIXES = [
  "/login",
  "/signup",
  "/signout",
  // The profile step a Discord sign-in lands on. It is dynamic for the same reason the sign-in page is: it reads a
  // session and answers with the account's own half-typed form.
  "/welcome",
  // Settings read and write account state, so the signed-in origin owns them, not a static shell.
  "/settings",
  // The home page names this account's friends and saved assets, and no snapshot can. The anonymous answer is the
  // same page for everyone, so the edge caches it for a minute.
  "/home",
  // The root is the origin's permanent redirect to `/home`, for the same reason.
  "/",
  // The product pages read the catalog, saved assets, the look record or the friendship table.
  "/catalog",
  "/experiences",
  "/listings",
  "/recent",
  "/discover",
  "/search",
  "/character",
  "/friends",
  "/auth/",
  "/v1/",
  "/admin/",
  // Pages owns `/assets/`; the origin's own pages link its copies under this prefix.
  "/static/",
  "/users/",
  // The short name people type for their own page. It is the origin's redirect to `/users/me`, so it has to be proxied
  // for the same reason the canonical profile is; Pages would answer its 404.
  "/profile",
];

// Must agree with `http::edge::is_dynamic`. A trailing-slash prefix owns everything under it; a page prefix owns
// itself and its children, never a word that merely starts the same. The root is one page: `/` as a plain prefix would
// be the empty prefix and every request would be proxied.
function isDynamic(path) {
  return DYNAMIC_PREFIXES.some((prefix) => {
    if (prefix === "/") {
      return path === "/";
    }
    if (prefix.endsWith("/")) {
      return path === prefix.slice(0, -1) || path.startsWith(prefix);
    }
    return path === prefix || path.startsWith(prefix + "/");
  });
}

function hex(bytes) {
  return [...new Uint8Array(bytes)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

async function digestOf(bytes) {
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
}

// D4 binds the signature to the body as well as the path: a captured header cannot carry different bytes.
// The body is buffered rather than streamed, because a Request built from another Request is what threw on
// every POST here (Cloudflare error 1101), and the origin caps bodies at a megabyte anyway.
async function readBody(request) {
  if (request.method === "GET" || request.method === "HEAD") {
    return new Uint8Array(0);
  }
  return new Uint8Array(await request.arrayBuffer());
}

// The secret travels base64url, the same way the origin stores it. Signing the encoded text instead of the
// decoded bytes would produce a signature the origin never accepts, and every dynamic request would be a 404.
function keyBytes(secret) {
  const base64 = secret.replace(/-/g, "+").replace(/_/g, "/");
  const padded = base64 + "=".repeat((4 - (base64.length % 4)) % 4);
  return Uint8Array.from(atob(padded), (character) => character.charCodeAt(0));
}

async function signature(secret, method, path, digest, timestamp) {
  const encoder = new TextEncoder();
  const key = await crypto.subtle.importKey(
    "raw",
    keyBytes(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  // Must match `signing_input` in crates/decay-web/src/http/edge.rs.
  const body = encoder.encode(`${method}\n${path}\n${digest}\n${timestamp}`);
  const signed = await crypto.subtle.sign("HMAC", key, body);
  return hex(signed);
}

export function createRouter(options) {
  const {
    bucket,
    mapKey = "site/manifest.json",
    origin = null,
    originSecret = null,
    fetchOrigin = (request) => fetch(request),
    now = () => Date.now(),
  } = options;

  let cached = null;
  let cachedAt = 0;

  async function loadMap() {
    const at = now();
    if (cached && at - cachedAt < MAP_TTL_MS) {
      return cached;
    }
    const object = await bucket.get(mapKey);
    if (!object) {
      cached = null;
      cachedAt = at;
      return null;
    }
    const text = await object.text();
    cached = JSON.parse(text);
    cachedAt = at;
    return cached;
  }

  async function serveObject(key, status, cache) {
    const object = await bucket.get(key);
    if (!object) {
      return new Response("not found", { status: 404, headers: { "content-type": "text/plain" } });
    }
    return new Response(object.body, {
      status,
      headers: {
        "content-type": HTML,
        "cache-control": cache,
        "x-content-type-options": "nosniff",
        "referrer-policy": "no-referrer",
      },
    });
  }

  async function fallback(map) {
    if (!map || !map.fallback || !map.fallback.object) {
      return new Response("not found", { status: 404, headers: { "content-type": "text/plain" } });
    }
    return serveObject(map.fallback.object, 404, "no-store");
  }

  async function fetch(request) {
    const url = new URL(request.url);
    const path = url.pathname;

    // One host, one page. `www` is a CNAME to the Pages project, so without this the same page answers on two
    // hostnames: two caches, two sets of links, and a session cookie that does not match the apex.
    if (url.hostname.startsWith("www.")) {
      const target = new URL(request.url);
      target.protocol = "https:";
      target.hostname = url.hostname.slice("www.".length);
      return Response.redirect(target.toString(), 308);
    }

    if (isDynamic(path)) {
      if (!origin) {
        return new Response("not found", { status: 404, headers: { "content-type": "text/plain" } });
      }
      const target = new URL(path + url.search, origin);
      const body = await readBody(request);
      const headers = new Headers(request.headers);
      if (originSecret) {
        const timestamp = Math.floor(now() / 1000);
        headers.set(TIMESTAMP_HEADER, String(timestamp));
        headers.set(
          SIGNATURE_HEADER,
          await signature(originSecret, request.method, path, await digestOf(body), timestamp),
        );
      }
      const forwarded = new Request(target, {
        method: request.method,
        headers,
        body: body.byteLength ? body : null,
        redirect: "manual",
      });
      return fetchOrigin(forwarded);
    }

    const map = await loadMap();
    if (!map || map.version !== 1) {
      return fallback(map);
    }
    const page = map.pages.find(
      (entry) => entry.path === path || entry.path === path.replace(/\/?$/, "/"),
    );
    if (!page) {
      return fallback(map);
    }
    return serveObject(page.object, page.status, page.cache);
  }

  return { fetch };
}

export default {
  async fetch(request, env) {
    return createRouter({
      bucket: env.SITE,
      mapKey: env.MAP_KEY || "site/manifest.json",
      origin: env.ORIGIN || null,
      originSecret: env.ORIGIN_SECRET || null,
      // A proxy hands redirects back to the browser. Following them here would send the request back
      // through this same route and loop until the CPU limit kills it.
      fetchOrigin: (request) => fetch(request, { redirect: "manual" }),
    }).fetch(request);
  },
};
