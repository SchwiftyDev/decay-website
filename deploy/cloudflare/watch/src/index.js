// The external monitor (item 0b): the one part of "is the site up" that does not run on the origin.
//
// A scheduled Worker checks two facts every fifteen minutes and writes the answer to
// `decay-public` at `health/latest.json`: whether the origin answers, and how old the newest
// sealed dump in `decay-backups` is. `GET /` renders that object as a page.
//
// What this is not: it does not notify anyone. Cloudflare's free plan has no HTTP health-check
// product and no alerting on a Worker's own probe, so a stopped origin is *recorded* within
// fifteen minutes and *noticed* only when a person opens /status. Alert delivery is still owed
// and is named in the plan; claiming otherwise would be the same class of lie as a green drill.
//
// The check never trusts a status code alone: a 502 from the tunnel and a 200 from the origin are
// different facts, and only 2xx counts as up.

const KEY = "health/latest.json";
// The dump is written daily at 03:00; 36 hours is one missed night plus slack, so a single
// skipped run does not read as an outage and two do.
const BACKUP_LIMIT_HOURS = 36;
const PROBE_TIMEOUT_MS = 10_000;

const HTML = "text/html; charset=utf-8";

function escape(value) {
  return String(value ?? "").replace(/[&<>"']/g, (character) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  })[character]);
}

async function probe(origin, fetchOrigin) {
  const started = Date.now();
  try {
    const response = await fetchOrigin(`${origin}/healthz`, {
      signal: AbortSignal.timeout(PROBE_TIMEOUT_MS),
    });
    const ms = Date.now() - started;
    return { ok: response.status >= 200 && response.status < 300, status: response.status, ms };
  } catch (error) {
    return { ok: false, status: 0, ms: Date.now() - started, error: String(error && error.message || error) };
  }
}

async function newestDump(bucket) {
  const listing = await bucket.list({ prefix: "postgres/", limit: 1000 });
  let newest = null;
  for (const object of listing.objects) {
    if (!newest || object.uploaded > newest.uploaded) {
      newest = object;
    }
  }
  if (!newest) {
    return null;
  }
  return { key: newest.key, uploaded: new Date(newest.uploaded).toISOString() };
}

export function createWatch(options) {
  const {
    bucket,
    // Two buckets, because they are two different grants: `decay-public` holds the page the status
    // answer is written to, `decay-backups` holds the dumps whose age is the second fact. Binding
    // one to the other was the first version's bug and it read as "no backup has ever been taken".
    backups = bucket,
    origin = "https://origin.d8.ie",
    fetchOrigin = (url) => fetch(url),
    now = () => Date.now(),
    // `GET /run` takes a check outside the cron so an operator can refresh the record instead of
    // waiting for the next quarter hour, and so the deploy can prove the check ran. Absent (or
    // empty) it is a 404: a monitor anyone can trigger is a way to burn the request budget.
    runKey = null,
  } = options;

  async function check(previous = null) {
    const originState = await probe(origin, fetchOrigin);
    const dump = await newestDump(backups).catch(() => null);
    const ageHours = dump ? (now() - Date.parse(dump.uploaded)) / 3_600_000 : null;
    const backupOk = ageHours !== null && ageHours < BACKUP_LIMIT_HOURS;
    const failures = originState.ok ? 0 : (previous?.origin?.failures || 0) + 1;
    return {
      checked_at: new Date(now()).toISOString(),
      ok: originState.ok && backupOk,
      origin: { ...originState, failures },
      backup: {
        ok: backupOk,
        key: dump?.key ?? null,
        uploaded: dump?.uploaded ?? null,
        age_hours: ageHours === null ? null : Number(ageHours.toFixed(2)),
        limit_hours: BACKUP_LIMIT_HOURS,
      },
    };
  }

  async function latest() {
    const object = await bucket.get(KEY);
    if (!object) {
      return null;
    }
    try {
      return JSON.parse(await object.text());
    } catch {
      return null;
    }
  }

  function page(state) {
    if (!state) {
      return `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="robots" content="noindex, nofollow"><title>Decay status</title></head><body><main id="main"><h1>No check has run yet</h1><p>The monitor writes its first result within fifteen minutes of the cron trigger.</p></main></body></html>`;
    }
    const mark = (ok) => (ok ? "up" : "DOWN");
    return `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="robots" content="noindex, nofollow"><title>Decay status</title></head><body><main id="main"><h1>Decay status: ${state.ok ? "ok" : "attention"}</h1><p>Checked ${escape(state.checked_at)}, fifteen-minute cadence.</p><dl><dt>Origin</dt><dd>${mark(state.origin.ok)} - HTTP ${escape(state.origin.status)} in ${escape(state.origin.ms)} ms (${escape(state.origin.failures)} consecutive failure(s))</dd><dt>Newest backup</dt><dd>${mark(state.backup.ok)} - ${state.backup.key ? escape(state.backup.key) : "none"} written ${escape(state.backup.uploaded)}, ${escape(state.backup.age_hours)} h old (limit ${escape(state.backup.limit_hours)} h)</dd></dl><p>This page is not alerting: it is the record a person reads.</p></main></body></html>`;
  }

  return {
    async fetch(request) {
      const url = new URL(request.url);
      if (url.pathname === "/run") {
        if (!runKey || request.headers.get("x-decay-run") !== runKey) {
          return new Response("not found", { status: 404 });
        }
        const state = await check(await latest());
        await bucket.put(KEY, JSON.stringify(state, null, 2), {
          httpMetadata: { contentType: "application/json" },
        });
        return new Response(JSON.stringify(state, null, 2), {
          status: 200,
          headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" },
        });
      }
      const state = await latest();
      if (url.pathname === "/status.json") {
        return new Response(JSON.stringify(state ?? {}, null, 2), {
          status: state ? 200 : 503,
          headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" },
        });
      }
      return new Response(page(state), {
        status: 200,
        headers: {
          "content-type": HTML,
          "cache-control": "no-store",
          "x-content-type-options": "nosniff",
          "referrer-policy": "no-referrer",
        },
      });
    },

    async scheduled() {
      const previous = await latest();
      const state = await check(previous);
      await bucket.put(KEY, JSON.stringify(state, null, 2), {
        httpMetadata: { contentType: "application/json" },
      });
      return state;
    },
  };
}

export default {
  async fetch(request, env) {
    return createWatch({
      bucket: env.SITE,
      backups: env.BACKUPS || env.SITE,
      origin: env.ORIGIN || "https://origin.d8.ie",
      runKey: env.RUN_KEY || null,
    }).fetch(request);
  },
  async scheduled(event, env, ctx) {
    ctx.waitUntil(
      createWatch({
        bucket: env.SITE,
        backups: env.BACKUPS || env.SITE,
        origin: env.ORIGIN || "https://origin.d8.ie",
      }).scheduled(),
    );
  },
};
