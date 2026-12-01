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
  // The product pages read the market, saved assets, the look record or the friendship table.
  "/market",
  "/catalog",
  "/games",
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

// Product reads that are rendered pages (I6). These prefixes are still dynamic on the origin - a query string asks it
// for a live answer, and a path the map does not name yet belongs to it - but when the map names the exact path the
// object *is* the page, and the edge serves it with the origin stopped. That is what makes `/market` part of the
// offline contract instead of a 503.
//
// `/games` is deliberately absent. A game's page renders the visitor's own launch form, so a snapshot of it can only
// say "sign in" to a player who already is. Every game path therefore reaches the origin, which has the session.
const PRODUCT_PREFIXES = [
  "/market",
  "/catalog",
  "/experiences",
  "/listings",
  "/recent",
  "/discover",
  "/search",
];

// A path a rendered page can answer. A prefix owns its children here; the map lookup is what stops that from meaning
// "every unknown path under /market is a page".
function productRead(path) {
  return PRODUCT_PREFIXES.some(
    (prefix) => path === prefix || path.startsWith(prefix + "/") || path === prefix + "/",
  );
}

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

  // The object, or `null` when the bucket does not hold it. The split exists so a caller can tell "the map named
  // something the bucket lacks" from "the path is not in the map": the first is a broken publish and gets the fallback
  // shell *with the page's status* plus `x-decay-missing`, the second is an ordinary 404.
  async function objectResponse(key, status, cache) {
    const object = await bucket.get(key);
    if (!object) return null;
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

  async function serveObject(key, status, cache) {
    return (
      (await objectResponse(key, status, cache)) ??
      new Response("not found", { status: 404, headers: { "content-type": "text/plain" } })
    );
  }

  // R-DEGRADE: the origin is one machine, so its absence is a state this edge renders. Only `/` and
  // `/home` have copy shells; an account path is a 503, never a stale page that pretends to be signed in.
  const DEGRADABLE = new Set(["/", "/home"]);

  // Cloudflare answers a dead tunnel with its own error page rather than throwing: 502 when the tunnel has
  // no healthy origin, 530 when its hostname does not resolve, 521-526 when the origin is unreachable or
  // timed out. Measured on d8.ie (2026-11-30): stopping `decayorigin` produced a **502**, so a check that
  // only covered 52x passed Cloudflare's page to the browser instead of R-DEGRADE's answer. 503 is absent
  // on purpose - the origin answers 503 itself (`Discord not configured`) and that is a real answer, not an
  // outage, so degrading it would hide a working page behind a fake one.
  const originFailed = (status) =>
    status === 502 || status === 504 || (status >= 520 && status <= 530);

  function pageFor(map, path) {
    if (!map || map.version !== 1) {
      return null;
    }
    return (
      map.pages.find(
        (entry) => entry.path === path || entry.path === path.replace(/\/?$/, "/"),
      ) || null
    );
  }

  async function degraded(path) {
    const shell = path === "/" ? "/" : path.replace(/\/+$/, "");
    if (DEGRADABLE.has(shell)) {
      const map = await loadMap();
      const page = pageFor(map, shell);
      if (page) {
        const response = await serveObject(
          page.object,
          page.status,
          `${page.cache}, stale-if-error=86400`,
        );
        response.headers.set("x-decay-degraded", "1");
        return response;
      }
    }
    // `/v1` is a JSON API, so its outage is JSON: a client that parses every answer as JSON must not meet a paragraph.
    if (path === "/v1" || path.startsWith("/v1/")) {
      return new Response(
        JSON.stringify({
          error: "unavailable",
          sentence: "The account service is offline. Try again shortly.",
        }),
        {
          status: 503,
          headers: {
            "content-type": "application/json; charset=utf-8",
            "cache-control": "no-store",
            "retry-after": "30",
            "x-decay-degraded": "1",
          },
        },
      );
    }
    return new Response(
      "The account service is offline. The rest of the site is still here; try again shortly.\n",
      {
        status: 503,
        headers: {
          "content-type": "text/plain; charset=utf-8",
          "cache-control": "no-store",
          "retry-after": "30",
          "x-decay-degraded": "1",
        },
      },
    );
  }

  async function fallback(map, status = 404) {
    if (!map || !map.fallback || !map.fallback.object) {
      return new Response("not found", { status: 404, headers: { "content-type": "text/plain" } });
    }
    return serveObject(map.fallback.object, status, "no-store");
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

    // The map is read before the proxy decision so a rendered product page can win over the origin. A query string is a
    // live read and stays the origin's; so does a path the map does not name, which is a game published since the last
    // render. The map is cached for a minute, so this costs one R2 read a minute, not one per request.
    const map = await loadMap();
    const rendered = !url.search && productRead(path) ? pageFor(map, path) : null;

    if (isDynamic(path) && !rendered) {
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
      let response;
      try {
        response = await fetchOrigin(forwarded);
      } catch (error) {
        return degraded(path);
      }
      // A dead Tunnel answers 502/52x/530 rather than throwing; both mean the same thing to a browser.
      if (originFailed(response.status)) {
        return degraded(path);
      }
      return response;
    }

    if (!map || map.version !== 1) {
      return fallback(map);
    }
    const page = map.pages.find(
      (entry) => entry.path === path || entry.path === path.replace(/\/?$/, "/"),
    );
    if (!page) {
      return fallback(map);
    }
    const served = await objectResponse(page.object, page.status, page.cache);
    if (served) return served;
    // **The map named an object the bucket does not hold.** A publish whose map was written last can still lose an
    // object to a bucket policy, a sweep or a half-uploaded capture, and the reader's answer must be a page rather than
    // a blank body or Cloudflare's error. The fallback shell carries the page's own status, the header says which object
    // was missing so the deploy check and the logs can name it, and the response is never cached.
    const shell = await fallback(map, page.status);
    shell.headers.set("x-decay-missing", page.object);
    console.warn(`[decay-router] map names a missing object: ${page.object} for ${page.path}`);
    return shell;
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
