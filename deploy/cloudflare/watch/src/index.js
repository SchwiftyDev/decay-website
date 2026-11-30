// The external monitor (item 0b, I8): the one part of "is the site up" that does not run on the origin.
//
// A scheduled Worker checks three facts every five minutes and writes the answer to `decay-public` at
// `health/latest.json`: whether the origin's process answers (`/healthz`), whether its database answers (`/readyz`), and
// how old the newest sealed dump in `decay-backups` is. `GET /` renders that object as a page.
//
// It is the **only** status writer. The router Worker used to fold its own five-minute probe into `status/edge.json`,
// but the zone routes `d8.ie/status*` to this script, so that object was written and never read - a second answer to
// "is it up" that nothing could see. One monitor, one object, one page.
//
// What this is not: it does not notify anyone. Cloudflare's free plan has no HTTP health-check product and no alerting on
// a Worker's own probe, so a stopped origin is *recorded* within five minutes and *noticed* only when a person opens
// `/status`. Alert delivery is still owed and is named in the plan; claiming otherwise would be the same class of lie as
// a green drill.
//
// The check never trusts a status code alone: a 502 from the tunnel and a 200 from the origin are different facts, and
// only 2xx counts as up. The published `origin.state` is the folded answer - three consecutive failures mark it down and
// two consecutive successes mark it up - so one slow second cannot change the answer twice. The immediate probe result
// stays in `origin.ok`, because a reader of the object is entitled to both facts.

const KEY = "health/latest.json";
// The dump is written daily at 03:00; 36 hours is one missed night plus slack, so a single
// skipped run does not read as an outage and two do.
const BACKUP_LIMIT_HOURS = 36;
const PROBE_TIMEOUT_MS = 10_000;
// Three failures down, two successes up (I8's sentence): the streak, not the last answer, is what moves the state.
const STATUS_DOWN_AFTER = 3;
const STATUS_UP_AFTER = 2;

const HTML = "text/html; charset=utf-8";

function escape(value) {
  return String(value ?? "").replace(/[&<>"']/g, (character) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  })[character]);
}

async function probe(url, fetchOrigin) {
  const started = Date.now();
  try {
    const response = await fetchOrigin(url, { signal: AbortSignal.timeout(PROBE_TIMEOUT_MS) });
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

// One probe's effect on the published state. Pure, so the thresholds can be tested without a cron, a bucket or a clock.
//
// `probes` is what the origin answered: `live` is the process (`/healthz`) and `ready` adds its database (`/readyz`).
// The origin moves only on a streak; the database follows readiness directly, because a database that does not answer
// is not a question of streaks - the origin says so itself, per request.
export function nextStatus(previous, probes, now) {
  const base =
    previous && previous.version === 1
      ? previous
      : { version: 1, origin: {}, database: {}, changed: now };
  // The streak lives under `origin` in the object the monitor writes, so a restart of this function reads it from
  // there; the top-level copy is what the first version wrote and is still read so an old object is not a reset.
  const state = {
    version: 1,
    origin: { ...base.origin },
    database: { ...base.database },
    failures: base.failures ?? base.origin?.failures ?? 0,
    successes: base.successes ?? base.origin?.successes ?? 0,
    changed: base.changed,
    updated: now,
  };
  const originState = base.origin && base.origin.state ? base.origin.state : "unknown";
  state.origin.state = originState;
  if (!state.database.state) {
    state.database.state = "unknown";
  }

  if (probes && probes.ready) {
    state.successes += 1;
    state.failures = 0;
    state.database.state = "up";
    if (state.successes >= STATUS_UP_AFTER) {
      if (state.origin.state !== "up") state.changed = now;
      state.origin.state = "up";
    }
  } else if (probes && probes.live) {
    // The process answers and its database does not: the origin is up and the product is degraded.
    state.failures = 0;
    state.successes += 1;
    state.database.state = "down";
    if (state.origin.state !== "up") {
      state.origin.state = "up";
      state.changed = now;
    }
  } else {
    state.failures += 1;
    state.successes = 0;
    state.database.state = "unknown";
    if (state.failures >= STATUS_DOWN_AFTER && state.origin.state !== "down") {
      state.origin.state = "down";
      state.changed = now;
    }
  }
  return state;
}

export function createWatch(options) {
  const {
    bucket,
    // Two buckets, because they are two different grants: `decay-public` holds the page the status
    // answer is written to, `decay-backups` holds the dumps whose age is the third fact. Binding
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
    const live = await probe(`${origin}/healthz`, fetchOrigin);
    const ready = await probe(`${origin}/readyz`, fetchOrigin);
    const dump = await newestDump(backups).catch(() => null);
    const ageHours = dump ? (now() - Date.parse(dump.uploaded)) / 3_600_000 : null;
    const backupOk = ageHours !== null && ageHours < BACKUP_LIMIT_HOURS;

    const folded = nextStatus(previous, { live: live.ok, ready: ready.ok }, now());
    return {
      version: 1,
      checked_at: new Date(now()).toISOString(),
      ok: live.ok && ready.ok && backupOk,
      origin: {
        ...live,
        state: folded.origin.state,
        failures: folded.failures,
        successes: folded.successes,
      },
      database: {
        ...ready,
        state: folded.database.state,
      },
      backup: {
        ok: backupOk,
        key: dump?.key ?? null,
        uploaded: dump?.uploaded ?? null,
        age_hours: ageHours === null ? null : Number(ageHours.toFixed(2)),
        limit_hours: BACKUP_LIMIT_HOURS,
      },
      changed: folded.changed,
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
      return `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="robots" content="noindex, nofollow"><title>Decay status</title></head><body><main id="main"><h1>No check has run yet</h1><p>The monitor writes its first result within five minutes of the cron trigger.</p></main></body></html>`;
    }
    const mark = (ok) => (ok ? "up" : "DOWN");
    const origin = state.origin ?? {};
    const database = state.database ?? {};
    return `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="robots" content="noindex, nofollow"><title>Decay status</title></head><body><main id="main"><h1>Decay status: ${state.ok ? "ok" : "attention"}</h1><p>Checked ${escape(state.checked_at)}, five-minute cadence.</p><dl><dt>Origin</dt><dd>${mark(origin.ok)} - HTTP ${escape(origin.status)} in ${escape(origin.ms)} ms (${escape(origin.failures)} consecutive failure(s), state ${escape(origin.state)})</dd><dt>Database</dt><dd>${mark(database.ok)} - state ${escape(database.state)}</dd><dt>Newest backup</dt><dd>${mark(state.backup.ok)} - ${state.backup.key ? escape(state.backup.key) : "none"} written ${escape(state.backup.uploaded)}, ${escape(state.backup.age_hours)} h old (limit ${escape(state.backup.limit_hours)} h)</dd></dl><p>This page is not alerting: it is the record a person reads.</p></main></body></html>`;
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
