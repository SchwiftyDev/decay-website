# Decay Website: Directives for a Perfect Website

A short, enforceable rule set for building the Decay website: the front door, account system, creator dashboard, directory browser, docs and download pages of the platform.

## 1. What "perfect" means here

A website cannot be perfect. It can **match a written spec, inside a stated threat model, with every unverified assumption listed**. The honest ceiling:

- **A wrong spec is the biggest risk.** Proof shows code matches the spec, not that the spec is right.
- **One AI writing everything shares its blind spots.** Spec, code, tests and audit written by the same model fail together.
- **People are the attack surface.** Phishing, account recovery, support staff and insiders sit outside any proof.
- **Trusted base.** Compilers, kernels, cloud, DNS and certificate authorities are trusted, not verified.
- **Taste is not mechanical.** "Restrained and polished" needs a human to sign the baseline.

Every directive below has a mechanical check, or is marked as needing a human.

## 2. The governing idea

Decay's design says the platform is "a discovery and trust layer", not a gatekeeper, and that nothing about joining a running shard may require the platform to be reachable. The website inherits that rule:

> **The website is a signpost, not a dependency. If it is down, every running game keeps running.**

The site is also a client of the platform, never a privileged path. It uses the same APIs the editor uses, and it never owns money, inventory or player state. The Platform Data Actor stays the system of record (D-29).

## 3. Directives

### A. Method

**W1. Spec before code.** Write numbered requirements, a threat model, a legal matrix (age bands, privacy, payouts), quantified budgets and an assumptions list before any code. Ambiguity takes the most conservative reading and goes to a human. *Check:* a traceability script links each module to requirement IDs and each requirement to tests. CI fails on orphans.

**W2. Human ratification is a deploy-blocking artifact.** Spec changes, threat-model changes, legal interpretations and visual baselines need signatures from named humans, each over the hash of the exact diff, with an expiry. *Check:* the deploy gate verifies signatures. Planted wrong items (canaries) measure whether reviewers actually catch errors.

**W3. Verification tiers by severity.** Severity = blast radius × irreversibility × exploitability. The score sets a minimum tier:

| Tier | Method | Applies to |
| --- | --- | --- |
| A | Machine-checked proof (Verus, Kani) | Join-token and launch-token logic, authorization decision, recovery and session state machines, payout-view permissions |
| B | Model checking (TLA+) | Recovery flow, publish-state transitions (draft, staged, live, rolled\_back) |
| C | Property tests, differential tests, fuzzing | All parsers, upload pipeline, API |
| D | Example and end-to-end tests | User journeys |

If the required tier is infeasible, shrink the component or record a ratified waiver. Every proof needs a non-vacuity witness. *Check:* a ledger maps each requirement to its tier and artifact. All proofs re-run on every build.

**W4. Independent verification, and the gates are tested too.** Evidence counts only from mechanisms that do not share the author's blind spots: compiler, solver, database constraints, fuzzers, third-party scanners, spec-blind tests. Every gate must fail on a deliberately planted violation. *Check:* each requirement names one independent checker. CI runs planted-violation builds. Quarterly, independent tooling seeds known bugs to measure audit recall.

**W5. Ground every external fact.** No API, flag, config key or package name comes from memory. Each is resolved against pinned, vendored source and exercised by a compiling test. *Check:* offline builds, lockfile allowlist diff, strict config parsers that reject unknown keys.

### B. Stack and data

**W6. One backend language, Rust.** First-party code uses `forbid(unsafe_code)`. Use mature libraries (hyper, rustls, sqlx). Routing is an exhaustive enum derived from the spec. The engine stays C++. The website must not share code with it, only wire formats and test vectors. *Why:* the compiler makes memory unsafety, data races and illegal states build errors, which is the strongest external verifier available to an AI. *Check:* the unsafe-forbid lint, dependency budget, an audit of dependencies for unsafe code.

**W7. PostgreSQL for web-owned data only, with strict schemas.** It holds sessions, creator-dashboard metadata, moderation queues, support records and content metadata. Every representable invariant is a constraint. The app role cannot run DDL. Default isolation is SERIALIZABLE for multi-row invariants. *Rule:* split into functional clusters (identity, content, moderation) only when a cluster's measured peak exceeds half its benchmarked ceiling, or when one failover would affect more users than the spec allows. *Check:* migration tests, compile-time query checks, a failover drill measuring the affected fraction.

**W8. The website never owns balances, items or player state.** It asks the Platform Data Actor, shows the answer, and sends commands with idempotency keys. Payout and balance pages are read views of the ledger. Nothing on the web computes a balance. *Why:* one source of truth removes duplication and drift between web and platform. *Check:* an architecture lint banning ledger tables in the web database, a reconciliation job, a double-submit test on every money command.

**W9. Parse at the boundary, no dual writes.** All input becomes a typed value or a rejection, with size, depth and time limits and linear-time regexes. Side effects use a transactional outbox with idempotent consumers. *Check:* fuzz every parser, fault-injection that kills processes between steps and asserts exactly-once effects.

**W10. Derived stores are disposable.** Cache, search index and CDN must rebuild from the source. Add a cache only when a load test shows the database is the bottleneck. The one up-front exception is the session cache (W13), stated openly. *Check:* an automated wipe-and-rebuild test.

### C. Security and identity

**W11. No self-written cryptography or auth primitives.** Use vetted libraries only (rustls, libsodium, a maintained WebAuthn library). Decay's Ed25519 (D-17) comes from one audited library behind one crypto-boundary module. *Check:* cargo-deny bans, that module is the only importer of primitives.

**W12. The web tier never holds platform signing keys.** Build-signing, join-token and directory keys live in a KMS or HSM in a separate role with its own network. The website can request a token, never mint one. Keys rotate through a rehearsed procedure. *Why:* a web compromise must not become a trust compromise for every shard. *Check:* a test showing the web role has no access to key material, and rotation drills.

**W13. Authentication.** Passkeys are primary. Passwords are allowed only where needed (including child accounts), hashed with Argon2id and checked against breached lists. Sessions are opaque 256-bit tokens stored as hashes, fronted by a bounded-TTL cache. No JWT for browser sessions. Revocation propagates within a spec'd number of seconds. *Check:* entropy and revocation-SLA tests, a credential-stuffing harness.

**W14. Account recovery is as strong as the strongest factor on the account.** An account with a passkey cannot be taken over by email alone. Valuable accounts get a time lock and notifications on every channel. Support staff can trigger recovery but never set credentials. Recovery revokes all sessions and cools down email changes and payouts. Minors' recovery involves the linked parent channel. *Check:* the state machine is model-checked, one test per takeover scenario, periodic red-team of the support flow.

**W15. Email is an attack surface.** Dedicated sending domains with SPF, DKIM, DMARC at reject, MTA-STS. Links are single-use, short-lived and bound to the action. Responses and timing never reveal whether an account exists. SMS is never the sole recovery factor. *Check:* DMARC reports, enumeration timing tests, link-replay tests.

**W16. The "Play" handoff is a hostile protocol.** The browser-to-client launch (a `decay://` link) carries only a single-use, short-lived, origin-bound code, never a session or long-lived token. The client exchanges the code over TLS. The link cannot make the client do anything except open a named experience. *Check:* replay, cross-origin and malformed-link tests, and a Tier A proof of the code's single use.

**W17. One deny-by-default authorization point.** The data layer is reachable only with an unforgeable `Authorized<Action, Resource>` token that only the authorization module can mint. Forgetting a check becomes a compile error. Creator dashboards show pseudonyms only: no page may reveal the account behind a pseudonym. *Check:* a route × role × ownership matrix generated from the spec, cross-user tests, a Tier A proof of the decision function.

**W18. Web hardening defaults.** Strict CSP, HSTS preload, `__Host-` cookies, CSRF tokens, rate limits. No third-party scripts, fonts or analytics. The only exception is a certified payment processor's hosted page, reached by redirect. Templates are context-aware and compiled, with raw-HTML sinks banned. *Check:* a crawl asserting zero third-party requests, header conformance tests, DAST, a lint banning raw sinks.

**W19. Supply chain integrity.** Vendored, hash-pinned dependencies under a numeric budget. Hermetic builds. The same source built in two environments must give bit-identical output. Signed artifacts with provenance, verified at deploy. *Check:* hash comparison, signature verification, cargo-vet and cargo-audit.

**W20. Downloads are verifiable end to end.** The download page serves the installer and a signed manifest (Ed25519, BLAKE3 hashes). The installer is code-signed. The page states the exact size and hash, works with JavaScript off, and never asks for elevation. This matches the per-user, no-UAC, 120 MB client promise (D-30). *Check:* an automated download-and-verify test from a clean machine, and a monitor that alarms if the hosted file hash differs from the signed manifest.

### D. Content, safety, privacy

**W21. User content is hostile data.** Creators upload icons, thumbnails, descriptions and screenshots. Text uses a small structured format rendered by first-party code, with no user HTML or CSS. Images are quarantined, sniffed, re-encoded in a sandbox, stripped of metadata, and served from a separate cookieless domain with `nosniff`. The server never fetches a user-supplied URL, except through a credential-free egress proxy that blocks internal ranges. *Check:* per-parser fuzzing, an XSS corpus on every render path, an SSRF suite including DNS rebinding.

**W22. Moderation follows the engine's pipeline.** Uploads go through hash-matching, classifiers and human review (D-15), evaluated against the viewer's age band, with signed decisions and creator appeals. Content waits in quarantine if a classifier is down. It never auto-publishes. Assume minors are present. Defaults for the under-13, 13-15 and 16-17 bands are restrictive, and an unknown band is treated as the most restrictive. *Check:* planted known-bad canaries through every pipeline, a model-outage drill, measured precision and recall. Review quality needs human audit.

**W23. Collect the minimum.** Each field has a purpose, a retention period and a deletion path. Export finishes in under five minutes, and hard erasure in under 24 hours (D-24), propagated to every derived store and backup window. *Check:* a schema diff against the field inventory and a canary account deleted across all stores.

**W24. Abuse and bot defense that does not lock people out.** Layered rate limits per IP, ASN, device and email domain, adaptive proof-of-work or privacy-preserving attestation at signup, and risk scores that only advise. Limits tolerate shared IPs (schools, carrier NAT). Every challenge has an accessible alternative. *Check:* an attack harness measuring attacker cost against false positives for screen-reader and shared-NAT users.

**W25. Staff tools are held to product standards.** Separate origin and network, phishing-resistant MFA, just-in-time access, field masking, four-eyes approval on destructive and financial actions, and logged break-glass only for database access. *Check:* a staff-role authorization matrix test and access-review reports.

**W26. Payouts have a fraud-resistant path.** Creator payouts (the 70%+ pool) use holds on new accounts, velocity limits, delays, four-eyes approval and daily reconciliation against processor records. *Check:* concurrent-interleaving tests, double-pay fault injection, reconciliation alarms.

### E. Frontend, design, docs

**W27. Server-rendered semantic HTML.** Links and forms first, then native elements, then CSS. A JavaScript island is allowed only for an interaction the spec lists as impossible natively (for example the upload previewer or a live directory list), each with a byte budget and a no-JS fallback. No SPA framework. Marketing, docs and download pages are fully static. *Check:* headless journeys with JS disabled, a JS byte budget, zero HTML validator errors.

**W28. Accessibility is a hard gate.** WCAG 2.2 AA minimum, native elements before ARIA, contrast computed from tokens, reflow at 400% zoom, reduced-motion and forced-colors honored, plain language for young readers. *Check:* axe or Pa11y plus scripted keyboard runs in CI. Automation covers only part of WCAG, so assistive-technology users must test before launch (human).

**W29. Restraint through tokens.** One token file is the only source of colors, spacing and type: a small palette, at most six type sizes, one self-hosted typeface subset, and only opacity and transform motion of 200 ms or less. Blobby is the one illustrative character. Show real in-engine screenshots, not mock renders, and label which quality tier they came from. No autoplay video or sound. *Check:* a stylelint ban on off-token values and screenshot-diff baselines. A human signs the baseline once (W2).

**W30. Internationalization from day one.** Strings externalized (ICU subset, matching D-23), logical CSS properties, tested at +40% text and right-to-left. Usernames and display names get Unicode normalization and confusable detection. *Check:* pseudo-localization CI, RTL screenshot diffs, a confusables corpus.

**W31. The API docs come from the engine, not from memory.** The Luau reference is generated from the binding registry, so every verb in `decay.*` is documented and nothing is documented that does not exist. Examples are executed in CI against the real engine. *Why:* the design's own test is that a stranger can guess an unseen domain's API three quarters of the time. Hand-written docs drift, and generated docs cannot. *Check:* CI fails on any undocumented or phantom verb and on any example that does not run.

### F. Performance and operations

**W32. Performance budgets are failing tests.** Defaults: 100 KB compressed or less for content pages (the installer is excluded), lab LCP 1.5 s or less on a throttled mid-range mobile profile, CLS 0.1 or less, field INP p75 200 ms or less from first-party, privacy-minimal real-user measurement on canary traffic. Per-endpoint p99 budgets, timeouts everywhere, retry budgets. *Check:* CI lab gates, a canary field gate, per-endpoint latency tests.

**W33. Capacity model and overload control.** Capacity comes from a spec-derived model, load-tested at 3x peak plus a soak test on production-shaped data. Priority classes (login, launch and purchase over browse over background), load shedding, bounded queues, request coalescing, jittered TTLs. A transaction-mode connection pooler fronts the database. *Check:* load and soak results against the model, a pool-exhaustion chaos test that must shed load and not collapse.

**W34. Central logic, dumb edge.** The CDN caches only static and anonymous content, with hashed immutable assets. Directory pages are cached for seconds, not minutes, and entries that fail signature verification are shown as untrusted, not hidden, matching the engine's own rule. Writes always go to the primary. *Check:* a stampede test on a viral experience page, a header test asserting nothing authenticated is cached.

**W35. Degradation ladder, and the site is never in a game's path.** Every dependency has documented failure behavior. Security and money paths fail closed. Content paths fail open with stale-if-error. The ladder, in order: disable live counts, then browse, then dashboards read-only, then a static page with download, docs and status. Running sessions are untouched at every rung. Targets: RTO 30 minutes and RPO 5 minutes (D-25). *Check:* a fault-injection matrix, quarterly failover drills with measured results, and a test that blocks the website entirely while a shard session stays up.

**W36. The deploy gate has no code bypass.** A signed manifest covers spec version, source hashes, lockfile, proofs, tests, SBOM and W2 signatures. Canary rollout with automatic rollback. Emergencies use only pre-ratified non-code levers: rollback to the last verified artifact, kill switches, rate limits and block rules, each listed, expiring and tested in both states. If the full suite exceeds its time budget (default 60 minutes), run the verified closure of the change per deploy and a full run nightly, and freeze deploys if the nightly run fails. *Check:* the deploy controller rejects unsigned manifests, and a drill shows each lever works without a code change.

**W37. Observability and self-audit.** Typed structured logs with no personal data, RED metrics, SLO burn alerts, a tamper-evident audit log anchored in external write-once storage, scheduled advisory and certificate checks, a penetration test and a bug bounty for independence. *Check:* canary-string log tests, game days, pen-test findings tracked to closure.

**W38. Simplicity is an enforced budget.** Numeric caps on dependencies, languages, deployable roles, data stores, endpoints and flags. Mutation testing finds dead or unasserted code, which is deleted. Every kill switch expires. The ground truth for "small enough to audit" is measured audit recall (W4), because size caps alone can be gamed. *Check:* a budget script in CI, a mutation-score threshold.

## 4. Deliberately rejected

- **Whole-system formal proof.** Too costly, and the spec is the real risk. Kept for Tier A only.
- **Microservices and Kubernetes by default.** One codebase with role-based deployment keeps the audit surface small. Split only for untrusted formats, higher privilege (key custody) or an order-of-magnitude scaling difference.
- **SPA and WebAssembly front ends.** They cost accessibility and performance. The engine's own WebAssembly port is a later product question, not a website one.
- **JWT browser sessions.** Revocation and algorithm-confusion risks with no benefit.
- **Event sourcing and CQRS.** Replay complexity outweighs the benefit.
- **Edge compute for dynamic logic.** Consistency problems, sparse vendor runtimes.
- **ML on any correctness or security path.** Classifiers may advise moderation, never decide it alone.
- **Web-owned ledger.** Two sources of truth for money is the failure W8 exists to prevent.
- **Blanket 100% coverage.** Replaced by mutation score.

## 5. Residual risks, ranked

| # | Risk | Mitigation |
| --- | --- | --- |
| 1 | The spec or a policy (safety, economy) is wrong | W1 and W2 ratification, independent spec review, staged beta |
| 2 | Correlated AI error across spec, code, tests and audit | W4 audit-recall seeding, a different model or human auditor periodically, external pen test |
| 3 | Human layer: phishing, recovery abuse, support social engineering, insiders | W14, W25, hardware keys, four-eyes, just-in-time access |
| 4 | Adversarial content beyond classifier capability (grooming, novel evasion) | W22 layering, human review, external child-safety audits |
| 5 | Economy fraud that adapts to controls | W26 holds and reconciliation, anomaly alerts, fraud red-teams |
| 6 | Trusted base and upstream infrastructure (compiler, Postgres, cloud, DNS, CAs, volumetric DDoS) | Pin and vendor, reproducible builds, registrar lock, CAA, two DNS providers, upstream scrubbing, a tested exit plan |
| 7 | Emergent scale failures (hot keys, retry storms, metastable states) | W33 overload control, gradual rollout, game days |
| 8 | Accessibility gaps and aesthetic drift | Assistive-technology testing, human-signed baselines |
| 9 | Regulatory change (age assurance, minors, payouts, tax) | Versioned spec, scheduled legal review, W2 ratification |

## 6. Open decisions for you

These came out of reading the Decay notes. They are logged so they are not decided by accident.

1. **Web scale target.** The numbers in W32 and W33 are placeholders until you give DAU and peak concurrency for the site, which is far smaller than game concurrency.
2. **Age assurance on the web.** D-16 defines bands, but not how a birthdate or parental consent is collected and verified on the site. This needs a legal-reviewed design before launch.
3. **Who runs the Play handoff.** W16 assumes the directory issues join tokens and the site only relays a launch code. Confirm the directory is the sole token issuer.
4. **Hosting of the site's database.** D-25 describes multi-region storage for the platform. Decide whether the web database shares that substrate or stays a separate, smaller Postgres.
