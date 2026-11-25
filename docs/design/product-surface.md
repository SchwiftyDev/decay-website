# The product surface: one stage, one record

This is the theory the character editor and the catalogue are drawn to. It exists because the
editor spent a while as a generic settings form: the shell's stage-and-shelf layout was written,
the form replaced it, and the shell's rules stayed behind and squeezed the live controls. A rule
that no page uses is not "in reserve" - it is a collision waiting to happen.

## The claim

**The body is the only image.** On `/character` the 3D stage is the single picture on the page.
Nothing else draws a garment, a swatch or a silhouette: those would be invented pixels standing in
for a piece that has real geometry. Everything outside the stage is a control, and a control is
drawn with a value, a border and a label.

**Everything you see is a field the server reads.** A control that changes nothing is noise, so an
empty channel collapses to one select, the side control appears only when something is worn, and
the adjustment field appears only beside a worn piece. There is no disabled mirror of state and no
"preview of a preview".

**The record is the truth, and the page is a projection of it.** `/character` renders the stored
look: the pinned body, the nine fit channels, the three tints, the worn pieces, their sides and
their numbers. What is saved is exactly what the page showed; a refusal names the field and the
bound, and the typed values survive it.

## Adjustment philosophy

An adjustment is a **physical statement, not a stylistic one**. It is stored as millimetres,
millidegrees and per-mille, bounded by the platform, and written as seven integers a person can
read, copy and argue with:

```
tx,ty,tz,rx,ry,rz,scale      0,10,0,0,30,0,1050
```

- **Readable beats smooth.** No slider hides the value. The field is tabular so two looks can be
  compared digit by digit, and a number can be pasted from a note.
- **Neutral is nothing.** The all-zero offset with scale 1000 stores no adjustment at all, so the
  canonical bytes, and the hash a preset or a session points at, stay honest.
- **Bounded by name.** An axis outside the bound is refused with the axis and the bound in the
  message, before anything is written.
- **Mirroring is a property of space, not a second button.** Choosing the other side negates the
  offset across the body's plane and the two rotations that swing across it; the up offset, the
  twist and the scale do not change. The side control *is* the mirror.
- **The numbers mean the same thing everywhere.** The island bakes them about the piece's own
  centroid; the engine reads the same integers. An adjustment is not a screen-space nudge.

## Body-modification philosophy

The body is a **base with declared channels**, never a costume:

- The body is a pinned `uuid@version`. A look never follows an update, because a new body version
  is a choice the wearer makes, not one a deploy makes for them.
- Proportions are nine per-mille channels around 1000. A channel that was never touched stores
  nothing, so "default" is an absence rather than a copy of today's default.
- Tints are three named channels (`skin`, `hair`, `eyes`), each `#rrggbb` or absent.
- Modifications are **additive and reversible**: every save is a revision, and restoring an older
  look writes those bytes as a *new* revision. Trying something can never destroy what was there.
- Nothing modifies the base in place. Fit, tint, pieces and adjustments are all layers the record
  composes, which is why a look can move between bodies without editing a mesh.

## Store philosophy

The catalogue answers "what is this?" before it asks for anything:

- The **facts come first**: owner, licence, price, custody, days, version, hash, bytes.
- A piece **shows itself**: a shipped garment's page leads with the stage wearing that one piece on
  the platform body, built without reading a store, so a signed-out reader sees it too.
- **One action.** "Wear this" is a single button that saves the look and lands in the editor. The
  favourite is one button. There is no cart theatre for a free wardrobe.
- **No invented inventory.** The catalogue lists what exists. A card that has no picture shows no
  picture; it does not show stock art.

## Colour, type, motion

Only `static/tokens.css` may name a colour, a space or a type size. The palette has one chromatic
role - red, for pending counts and destructive actions - and one accent, which is text at 92%. Art
is a quiet surface with a glint, not a gradient. Motion is a 120 ms opacity or transform on a
hover, focus or selection, and nothing moves on its own.

## What would fail this

- A wardrobe row narrower than its own select (the 4.5rem shell rule did exactly that).
- A garment tile with a coloured rectangle standing in for the mesh.
- A slider, a knob or a drag handle whose value the page cannot state as a number.
- A "disabled" copy of a control that the server would have refused anyway.
- Two pages styling the same record differently: the stage is one helper, and every page that shows
  a look calls it.

## The control language

One appearance for anything you type into or choose from, defined on the element rather than on a page:

- **Height and shape.** `--control-block-size` (2.625rem), `--radius`, a fill two steps above the canvas, and an edge
  drawn as a two-stop gradient with `background-clip: padding-box/border-box`. That technique is why there is no SVG
  and no wrapper element to keep in step with the input.
- **Three states, not five.** Base, hover (edge `--color-field-edge-hover`, fill one step up) and focus (edge
  `--color-field-edge-focus`, plus a `focus-visible` ring). A refusal uses `--color-danger-edge` and
  `--color-danger-text`, and it is never the only signal: the message names the field.
- **A select is not a different object.** Same fill, same edge, same three states, and a chevron drawn from two
  gradients so no literal colour rides along. The search pill's inner input is the one explicit opt-out, because the
  pill is the control there and the input is its text.
- **An exclusive choice of three is a segmented group.** Radios in the tree, labels as segments, `:checked` filled,
  one tab stop for the group, and it works with JavaScript off. A menu that hides two of three options is for long
  lists, not for this.
- **State is a chip, action is a button.** A chip has no border and a quiet fill; anything that writes is a button.
- **One primary per view**: light fill, dark text. Every other action is the quiet button, so the primary is a promise
  about where the click goes.
- **The save lives in the dock**, at the foot of the form beside the revision it will write.

A page may change a control's layout - its width, its grid column, its order - and nothing else. If a page needs a
different edge or fill, the token is wrong, not the page.
