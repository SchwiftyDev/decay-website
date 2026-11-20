# Open decisions

These came from the directives. They stay open until a named human records a
decision and its rationale. Code must take the most conservative reading.

| # | Decision | Conservative default in this foundation | Owner |
| --- | --- | --- | --- |
| 1 | Web scale target (DAU, peak concurrency) | No field capacity claims; limits are placeholders | Product + infrastructure |
| 2 | Web age assurance | Unknown age = most restrictive; no collection UI | Legal + safety |
| 3 | Who runs the Play handoff | Directory is assumed sole issuer; site only relays a launch code | Platform + directory |
| 4 | Hosting of the web database | Separate, smaller Postgres assumed | Infrastructure |
| 5 | Self-hosted typeface and visual baseline | System font fallback; no baseline signed | Design |
| 6 | Which surfaces ship first | None; `Surfaces::default()` is empty | Product |

## Decision record format

```
ID: OD-00N
Decision:
Alternatives rejected:
Threat-model impact:
Requirements affected:
Ratified by / date / diff hash:
Revisit trigger:
```
