# eikogram

The **Eikogram Drawing Model (EKM)** — the format-neutral vector drawing
super-model. One internal model for *drawing* semantics, of which file
formats are encodings: format models (for example
[`eikogram-svg`](https://github.com/eikogram/eikogram-svg-rs)) implement the
`ToDrawing` / `FromDrawing` projection traits in their own crates, and every
projection carries a `LossReport`.

## What the model holds

Format-free drawing semantics only — no EMF record names, no SVG element
names, no PostScript operators:

* **canvas state** — output dimensions, the preamble anchor applied to all
  content, and transform groups opened/closed around content;
* **geometry** — paths (move/line/cubic arc segments over `f64` points,
  y-down document pixels), rects, rounded rects, ellipses;
* **painting** — fills, strokes (resolved width, dash, caps, joins, miter
  limit), clip references;
* **text runs** — resolved placement, font identity, anchors, content;
* **raster references** — embedded images as opaque payload handles.

## Features

| feature    | effect                                                                 |
|------------|------------------------------------------------------------------------|
| `default`  | model-only; zero dependencies; the 0.1.x paint vocabulary              |
| `raster`   | the eikogram → `eikopixel` projection (`eikogram::raster`)             |
| `gradients`| the gradient/alpha paint vocabulary (linear/radial gradient fills)     |
| `diagnostics` | the diagnostics-v1 report model (`eikogram::diagnostics`)           |

## Diagnostics

The optional `diagnostics` feature carries the diagnostics-v1 report model
(formerly the standalone `lens-core` crate): the Rust model of the
[claricle/lens_core](https://github.com/claricle/lens_core) diagnostics wire
format, schema version 1. A `Report` carries a `Producer`, the `Profile`
checked, the verdict, the derived `Summary` and the ordered `Diagnostic`
list. The JSON form is the canonical JSON of the Ruby model: two-space
indent, schema member order, one trailing newline.

```toml
[dependencies]
eikogram = { version = "0.1", features = ["diagnostics"] }
```

```rust
use eikogram::diagnostics::{Citation, Diagnostic, Producer, Profile, Report};

let report = Report::new(
    Producer::new("eikogram-cgm-conform", "0.1.0"),
    Profile::new("webcgm-2.1", vec![Citation::new("https://www.w3.org/TR/WebCGM21/")]),
    vec![Diagnostic::error(
        "missing_profile_id",
        "webcgm.missing_profile_id",
        "METAFILE DESCRIPTION lacks the ProfileId:WebCGM keyword",
    )],
);
assert!(!report.is_valid());
```

The wire member naming follows the schema: the finding code is the `kind`
member on the wire, exposed as `Diagnostic::code` in Rust, the name the
format crates use. Unknown object members are permitted by the schema for
additive evolution and are ignored on deserialization.

`Report::from_json` (and serde's `Deserialize`) enforce the schema
invariants the Ruby model enforces: `schema_version` 1, non-empty required
strings, the summary derived from the diagnostics, and `valid` never true
alongside an error diagnostic.

The format crates (`eikogram-pdf`, `eikogram-cgm`) consume the report model
through their existing `eikogram` dependency with `features = ["diagnostics"]`.

## Usage

```toml
[dependencies]
eikogram = "0.1"
```

## Links

* crates.io: <https://crates.io/crates/eikogram>
* SVG format model: <https://github.com/eikogram/eikogram-svg-rs>
* License: BSD-2-Clause
