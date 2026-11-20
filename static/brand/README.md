# Decay brand assets

Copied from the workspace brand source at `icons/brand/`. These are the brand marks, not the
engine icon pack. `DefaultPack.svg` is deliberately not copied: it is a 108 KB editor icon sheet,
not a website asset, and it would spend the page budget without serving a public page.

| File | Use |
|---|---|
| `logo.svg` | Primary current-colour arch mark. Inline it when the page needs the mark. |
| `logo-circular.svg` | Current-colour mark with the circular view box. |
| `logo-solid.svg` | Fixed dark/off-white mark for app icons and places that cannot inherit colour. |
| `wordmark.svg` | Current-colour `DECAY` wordmark. |
| `mucay.svg` | Mascot, not a generic UI icon. |
| `mucay-circular.svg` | Circular mascot treatment. |
| `favicon.ico` | 256 px fallback for browsers that do not use the SVG favicon. |

`static/favicon.svg` is the fixed-colour mark from `logo-solid.svg`. The Cloudflare fallback also
ships `favicon.ico` as a fallback and uses the current-colour `logo.svg` and `wordmark.svg`
geometry inline, so the header is the real brand rather than a text approximation.

The SVGs are first-party and must stay first-party. Do not move them to a CDN, an icon font or a
third-party sprite. Do not copy the raw PSD sources into the website repository.

The Rust asset manifest does not yet list every brand file. Add the specific file to
`crates/decay-web/src/assets.rs` when a template starts using it, so the content hash and cache
policy are real.
