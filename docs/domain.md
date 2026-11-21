# Setting up `d8.ie` — do this in order

You do not need to understand DNS to finish this. Follow the steps top to bottom. Each one says where to click,
what you will see, and what to type. If something looks different from what is written here, stop at that step and
tell me what you see.

**You need three tabs open:** Blacknight (`cp.blacknighthosting.com`), Cloudflare (`dash.cloudflare.com`), and the
inbox you actually read mail in.

**Do not touch today:** Blacknight's *Private Nameservers* page, *Renew Domain*, *Transfer*, *Get EPP Code*, and
anything under *SSL*. None of them are needed, and two of them cost money.

Today has exactly **four** jobs: add the site at Cloudflare, copy the old DNS out, point Blacknight at Cloudflare,
turn on email forwarding. Everything about the website itself comes later (§8), when there is a server to point at.

---

## Step 1 — Add the site to Cloudflare (5 minutes)

1. Go to `dash.cloudflare.com` and sign in. If you already have an account, fine — it is the same account the
   project's `.env.cloudflare` belongs to.
2. On the home screen, click **Add a site** (top right, sometimes just **+ Add** → **Existing domain**).
3. Type `d8.ie` and click **Continue**.
4. Choose the **Free** plan. It is the default and it is the only one you want. Click **Continue**.
5. Cloudflare now scans DNS and shows a list of records it found. **Click Continue.** Do not edit anything here.
6. The next screen is titled **"Change your nameservers"** and shows **two hostnames** that look like:

   ```
   ada.ns.cloudflare.com
   bob.ns.cloudflare.com
   ```

   Yours will be different. These two lines are the only thing in this whole document you have to copy. **Write
   them down** (screenshot is fine). There is no IP address anywhere, and there is nothing else to install.

If step 6 shows a *third* name, that is normal for some zones; copy all of them and use them all in Step 3.

---

## Step 2 — Copy your old DNS (2 minutes, skip if the list is empty)

The moment you change nameservers, Blacknight stops answering for the domain and Cloudflare's copy becomes the only
truth. Anything not copied will stop working — most often a mailbox.

1. Blacknight → left menu **Domains** → **My Domains**.
2. `⋯` beside `d8.ie` → **Manage DNS** → pencil icon (**Edit Zone**).
3. Screenshot the whole list, or note every row: the type (`A`, `CNAME`, `MX`, `TXT`), the name, and the value.

For a domain with no site and no mailbox, the list is usually one parking `A` record — copy it anyway, and skip
Step 2b.

**2b.** In Cloudflare: **DNS → Records → Import and Export → Import**. Upload the file Blacknight's export
gives you, or add the few rows by hand with **Add record**. Delete any parking `A @` record afterwards.

---

## Step 3 — Point Blacknight at Cloudflare (3 minutes)

This is the only change you make at Blacknight.

1. Blacknight → **Domains** → **My Domains**.
2. Click the `⋯` menu beside `d8.ie` → **Manage Nameservers**.
3. Select **Use Custom Nameservers** (one of their help pages calls it "Use customer nameservers" — same thing).
4. You will see two or three empty boxes, possibly pre-filled with `ns1.blacknightdns.com`. **Empty every box
   first.** A leftover Blacknight nameserver in box 3 is the most common reason this half-works and takes days to
   diagnose.
5. Type the two Cloudflare hostnames from Step 1, one per box. Exactly as shown: lowercase, no `https://`, no
   trailing dot, no IP address.
6. Click **Change Nameservers**.

That's it. Nothing else at Blacknight, ever again — from now on all records live at Cloudflare.

---

## Step 4 — Wait, then check (usually under an hour, allow 48)

1. Cloudflare emails you with **"d8.ie is now active"**. Until then the zone exists but the world still asks
   Blacknight.
2. To check without waiting for the email, open a terminal on your machine and run:

   ```
   nslookup -type=NS d8.ie 1.1.1.1
   ```

   You want the answer to show **your two Cloudflare nameservers**. If it still shows `blacknightdns.com`, the
   change has not propagated yet — wait, do not redo Step 3.

Tell me when it is active and I will verify it from here, including the `.ie` delegation.

### Done — verified 2026-11-21

The delegation finished: `nslookup -type=NS d8.ie 1.1.1.1` answers `elaine.ns.cloudflare.com` and
`tate.ns.cloudflare.com`, and the zone reports `active` in the account's API. Step 5's records are published
(three `MX` routes, `v=spf1 include:_spf.mx.cloudflare.net ~all`, DKIM at `cf2024-1._domainkey`, DMARC
`p=none`), but Email Routing has **no verified destination address** yet, so `hello@d8.ie` does not deliver
until one is added and confirmed. Step 6's DNSSEC is still off.

Interim hosting: the apex and `www` are proxied `CNAME`s to `decay-website.pages.dev` and both are Pages custom
domains, so `https://d8.ie/` serves the product shell. That is the stopgap D45 allows, not the final shape — D1
says Pages is not the product host, so P2 moves the apex to a Worker custom domain and leaves `static.d8.ie`
to the R2 bucket (which does not exist yet, and nothing on the page references it).

### Where the switch is stuck — ask three servers

Three servers matter, and each answers a different question:

```
nslookup -type=NS  d8.ie a.ns.ie                     # what the .ie registry publishes
nslookup -type=SOA d8.ie ns1.blacknightdns.com       # does Blacknight still serve the zone
nslookup -type=SOA d8.ie elaine.ns.cloudflare.com    # does Cloudflare serve the zone
```

| `.ie` registry says | Blacknight says | Cloudflare says | Meaning |
|---|---|---|---|
| `ns1-4.blacknightdns.com` | answers `SOA` | ready | the change was not submitted — redo Step 3 |
| `ns1-4.blacknightdns.com` | `REFUSED` | answers `SOA` | **half-switched**: Blacknight has dropped the zone, the registry has not published Cloudflare yet. Nothing to do but wait. |
| `elaine` / `tate` … | anything | answers `SOA` | done; the zone is live |

The middle row is the one that makes `d8.ie` return `SERVFAIL` for everybody, mail included: resolvers are still sent to Blacknight, and Blacknight refuses. Only IEDR can end it, and it usually lasts minutes to a few hours.

If the middle row is still true after 24 hours, mail `help@blacknight.com` with:

```
d8.ie — nameserver change submitted on <date>. The .ie registry still publishes
ns1-4.blacknightdns.com, those servers return REFUSED for the zone, and my Cloudflare
nameservers (elaine.ns.cloudflare.com, tate.ns.cloudflare.com) already answer SOA.
Please update the delegation at IEDR.
```

---

## Step 5 — Turn on email forwarding `hello@d8.ie` (5 minutes, free)

This gives you an address on the domain without buying a mailbox. It **forwards** mail; it does not let the website
send anything (that is deferred on purpose — see §8).

1. Cloudflare → click `d8.ie` → left menu **Email** → **Email Routing**.
2. Click **Get started** (or **Enable Email Routing**).
3. It lists the records it wants to add: three `MX` entries (`route1.mx.cloudflare.net`, `route2…`, `route3…`
   with priorities 10, 20, 30) and one SPF `TXT`. Click **Add records and enable**. Cloudflare writes them for
   you — do not type them by hand.
4. If it complains that **MX records already exist**, go to **DNS → Records**, delete the old `MX` rows, and click
   the enable button again.
5. **Destination addresses** → **Add destination address** → type the personal inbox you actually read → **Save**.
6. Open that inbox and click the verification link Cloudflare just sent. The address shows as **Verified**.
7. **Routing rules** → **Custom addresses** → **Add address** → left box `hello`, right dropdown = your verified
   destination → **Save**.
8. Send a test message from your phone to `hello@d8.ie`. It should arrive in your inbox within a minute.

If the wizard offers a **DKIM** `TXT` record (`cf2024-1._domainkey` or similar), add it exactly as shown. If it
does not offer one, skip it.

---

## Step 6 — DMARC (2 minutes)

1. Cloudflare → `d8.ie` → **DNS → Records → Add record**.
2. Fill it in exactly:

   | Field | Value |
   |---|---|
   | Type | `TXT` |
   | Name | `_dmarc` |
   | Content | `v=DMARC1; p=none; rua=mailto:hello@d8.ie` |
   | TTL | `Auto` |

3. **Save.** `p=none` means "report, do not reject". Do not change it to `reject` — that is how a new domain
   starts silently eating its own mail.

---

## Step 7 — DNSSEC (only after Step 4 says Active)

Skipping this is safe. Doing it **early** breaks the whole domain, which is why it is last.

1. Cloudflare → `d8.ie` → **DNS → Settings** → **DNSSEC** → **Enable DNSSEC**.
2. It shows a **DS record**: key tag, algorithm, digest type, digest. Copy it.
3. Blacknight → **Domains → My Domains** → `⋯` → **Manage Domain** → **DNSSEC Management** → paste that DS
   record → save.
4. Check at `dnssec-debugger.verisignlabs.com` with `d8.ie` — it should report secure, not `SERVFAIL`.

   The values Cloudflare shows for this zone on 2026-11-21 (re-read them from the dashboard rather than trusting
   this copy if the key has rotated):

   ```
   d8.ie. 3600 IN DS 2371 13 2 58F5C85851D00C3BFFE3461A4536180ED87140EA1829A9FCE62D9897686068BD
   ```

   | Field | Value |
   |---|---|
   | Key tag | `2371` — this is the DNSKEY at the apex with flags 257, recomputed from the published key, not a guess |
   | Algorithm | `13` (ECDSAP256SHA256) |
   | Digest type | `2` (SHA-256) |
   | Digest | `58F5C85851D00C3BFFE3461A4536180ED87140EA1829A9FCE62D9897686068BD` |

   **No KEY record.** The registrar panel offers one; leave it empty and remove any row in it. KEY records were
   obsoleted by RFC 3445, the parent zone publishes only the DS, and a wrong or extra KEY row does nothing for
   validation. If a panel refuses to save without one, the field is protocol `3` (DNSSEC), flags `257`, algorithm
   `13`, public key = the `Public Key` value on the same Cloudflare card — but the correct action is to leave it out.

   **The key tag is the one field that breaks the domain if it is wrong.** A DS whose tag does not match the
   published DNSKEY makes every validating resolver answer `SERVFAIL` for the site and the mail, so check the tag
   character by character before saving, then wait for Cloudflare's DNSSEC status to leave `pending`.

If the domain ever returns `SERVFAIL` everywhere, you did step 7 before step 4 was done: delete the DS record at
Blacknight and it recovers.

---

## Step 8 — What comes later (do nothing now)

These need a server that does not exist yet. I will tell you when each is ready.

| When | What | Where |
|---|---|---|
| P2 (Worker exists) | `d8.ie` and `admin.d8.ie` become **Workers Custom Domains** | Worker → Settings → Domains & Routes → Add custom domain |
| P2 (bucket exists) | `static.d8.ie` becomes an **R2 Custom Domain** | R2 → `decay-public` → Settings → Custom Domains |
| P9 (relay exists) | `relay.d8.ie` → `A`/`AAAA` to the relay's Fly IPs, **proxy OFF (grey cloud)** | DNS → Records |

For all three, Cloudflare writes the DNS record itself. You never hand-type a CNAME to `workers.dev`, and there is
no IP address for the website at any point.

---

## Step 9 — If it goes wrong

| Symptom | Cause | Fix |
|---|---|---|
| Blacknight rejects the nameserver as invalid | a typo, a trailing dot, an `https://`, or an IP pasted into the box | re-enter the bare hostname, e.g. `ada.ns.cloudflare.com` |
| `nslookup -type=NS` still shows `blacknightdns.com` after 48 h | Step 3 was never submitted, or `.ie` (IEDR) rejected it | re-open **Manage Nameservers** and confirm both boxes hold Cloudflare names; if they do, mail `help@blacknight.com` |
| Cloudflare says **"pending nameserver update"** for days | same as above | same as above |
| `d8.ie` shows Cloudflare error **522/523** | an `A` record points at a server that is not running | expected before P2 — delete the `A` record |
| Mail to `hello@d8.ie` bounces after the switch | the old `MX` was not recreated | Step 5, and delete stale `MX` rows first |
| `SERVFAIL` for everything, zone never activated | half-switched delegation (see Step 4); with no `DS` present it is not DNSSEC | wait, or send the note in Step 4 after 24 h |
| `SERVFAIL` right after enabling DNSSEC | DS record does not match the zone | remove the DS at Blacknight (Step 7) |
| Email Routing cannot enable | an existing `MX` row conflicts | delete the old `MX` rows, retry |

---

## Step 10 — What to send back to me

Two lines, once Step 3 is submitted:

```
nameserver 1:
nameserver 2:
```

Then I verify `NS`, `MX`, `SPF`, `DMARC` and (if enabled) `DS` from here, and tell you the next thing to do. If a
step's screen does not match what is written, paste what you see and I will adjust the instruction instead of
guessing.

---

## Appendix — why these names exist

- `d8.ie` — the product itself. One hostname, so one cookie, so signing in works across every page (D2).
- `static.d8.ie` — images, CSS, fonts. Cookieless, so it is served straight from storage and does not spend the
  Worker's daily request allowance (D3).
- `admin.d8.ie` — moderation, behind a staff account plus a one-time code (D34).
- `relay.d8.ie` — game traffic for players without a public IP. Must stay unproxied, because Cloudflare's proxy
  handles web traffic, not game packets (D19, P9).
- `hello@d8.ie` — inbound forwarding only. The platform stores no email address until a sending provider exists,
  because a column that can never be filled is a lie (D35).

Cost: €36.99/year at Blacknight, Cloudflare Free, Email Routing and TLS all $0. Nothing here can create a bill.
