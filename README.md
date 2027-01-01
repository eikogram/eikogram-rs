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
| `tracing`  | the eikopixel → eikogram projection (`eikogram::tracing`), default off |
| `gradients`| the gradient/alpha paint vocabulary (linear/radial gradient fills)     |
| `diagnostics` | the diagnostics-v1 report model (`eikogram::diagnostics`)           |
| `layout`   | text layout (`eikogram::layout`): UAX #14 + kinsoku line breaks, UAX #9 bidi, box/glue/penalty line breaking, smart quotes, multi-run paragraphs; with `raster`, bidirectional and wrapped raster text |
| `pathops`  | geometry and path operations (`eikogram::pathops`, alias `ops`): anchor-based `PathData` ↔ `PathGeometry` adapters, curve-preserving booleans, Pathfinder/Shape Builder regions, Live Paint, offset and outline stroke, simplify, cubic fitting, live corners, shape recognition, arc-length, containment, flattening; off by default |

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


## Raster tracing (`tracing` feature)

`eikogram::tracing::trace(&eikopixel::Surface, &TracingOptions) ->
Result<(Drawing, LossReport), TracingError>` is the inverse of the raster
lane. It depends only on `eikopixel` and is off by default.

The **default** (`TracingMode::Exact`, `TracingOptions::new()`) is the 0.1.x
pipeline: every distinct colour is kept exactly, each 4-connected colour
region becomes one filled path on the pixel grid, with optional Douglas–Peucker
simplification (`simplify_tolerance`) and median-cut quantisation
(`max_colors`). Its defaults and output are unchanged, so claricle's default
PNG/DIB → vector lane behaves as before.

The **enhanced pipeline** — ported from craft-trace (craft-libs
`crates/trace`, clean-room from the potrace paper and classic colour
quantisation, MIT OR Apache-2.0; see `NOTICE`, `LICENSE-MIT`,
`LICENSE-APACHE`) — is selected by `mode` or by a `TracingPreset`:

| preset | mode / options |
|---|---|
| `Exact` | the 0.1.x default pipeline |
| `Auto Color` | Color, Automatic palette, 6 colours, Color detail 85, Paths 65, Corners 60, Noise 16 |
| `High Fidelity Photo` | Color, Full Tone palette, 64 colours, Color detail 85, Noise 5 |
| `Low Fidelity Photo` | Color, Limited, 20 colours, Noise 10 (Overlapping requested) |
| `3 Colors` / `6 Colors` / `16 Colors` | Color, Limited palette, Noise 15 / 8 / 8 |
| `Shades of Gray` | Grayscale, 8 levels, Noise 15 |
| `Black and White Logo` | Black and White, threshold 128, Noise 5, snap curves to lines, white ignored |
| `Sketched Art` / `Silhouettes` / `Line Art` / `Technical Drawing` | Black and White variants (threshold 150/200/128/128, Noise 20/90/20/1) |
| `Outline` | Black and White, thin areas as stroked centre lines, wider areas as 1 px outlines |
| `Flat Logo` | Color, Automatic palette, 8 colours, Paths 60, Noise 6, snap curves to lines |

`TracingOptions::preset(TracingPreset::…)` returns a preset's options;
`with_*` builders override individual fields (`mode`, `palette`, `method`,
`colors`, `color_detail`, `threshold`, `noise`, `paths`, `corners`,
`snap_curves_to_lines`, `shapes`, `strokes`, `fills`, `stroke_width`,
`swatches`, `ignore_white`).

What the enhanced pipeline does:

1. **Quantisation** — Black and White luminance threshold; Grayscale 1-D
   k-means over the luminance histogram; Color palettes: exact colours
   (`TracingPalette::Exact`), median cut with Otsu-gain cuts + Oklab-weighted
   k-means (`Limited`), `FullTone`, `Automatic` (flat-art detection and clean
   levels), and `DocumentLibrary` swatches. Anti-aliased blend pixels take no
   palette entry, noise-split colours are merged, and continuous-tone images
   are smoothed within their tones first.
2. **Noise removal** — whole 4-connected regions below `noise` merge, smallest
   first, into their most common neighbouring colour.
3. **Boundary following** — pixel-crack loops per colour layer, outer loops
   clockwise and holes counter-clockwise, diagonal pixels kept apart.
4. **Sub-pixel edges** — each crack moves to where the anti-aliased image says
   the edge really is; outlines are cut at junctions so abutting regions share
   one curve.
5. **Curves** — corner restoration, line fitting, circle/arc snapping
   (`snap_curves_to_lines`), least-squares cubic Bézier fitting (Schneider's
   algorithm) within the `paths` tolerance, and a guard that reverts a fit
   that strays.
6. **Shapes** — with `shapes`, outlines that are exactly a circle/ellipse,
   rectangle (square, rounded or rotated) or regular polygon are emitted as
   exact geometry; ellipses use `ArcTo` segments.
7. **Centre lines** — with `strokes`, components no wider than `stroke_width`
   are thinned (Guo–Hall), moved to the middle of the ink, and fitted as
   stroked paths; wider components are outlined with 1 px strokes when
   `fills` is off.

Output geometry is mapped onto `PathGeometry` segments: `MoveTo`, `LineTo`,
`CubicTo`, `ArcTo`, `Close`.

### Loss codes (faithful or loud)

`LossReport` records everything the pixel grid or the chosen mode cannot
represent: `partial-alpha`, `color-quantization`, `color-bands`,
`subpixel-boundary`, `small-region`, `polygon-limit`, `vertex-limit`,
`color-space`, and for the enhanced pipeline `thresholded`, `grayscale`,
`smooth-filter`, `noise-removal`, and `overlap-flattened`.

### Covered vs remaining from craft-trace

Covered: the quantisation modes above, continuous-tone smoothing, 4-connected
noise removal, boundary crack loops, sub-pixel edge placement (antisymmetric
from either side, thin-run and notch handling, smooth-area contours),
junction-cut shared fitting, cubic/line/arc/circle fitting, corner restoration,
snap-to-lines, shape recognition, and centre-line strokes (distance transform,
Guo–Hall thinning, skeleton graph with spur pruning, ink-centre placement,
width from the ink, curve fitting).

Remaining from craft-trace (documented, not yet ported): the full Flat Logo
coverage-field/unmixing pipeline (approximated by Automatic flat colour
quantisation, sub-pixel edges and corner restoration), gradient detection and
gradient fills (`color-bands` still records gradients as bands of flat
colour), `seam_fills`, auto grouping (parent paths), overlapping layer stacking
with enclosed-fill recursion (`Overlapping` falls back to abutting and records
`overlap-flattened`), JPEG deblocking, cut-edge settlement of semi-transparent
pixels, rare-colour preservation for Automatic, and thin-arm extraction from
wider shapes in centre-line mode.

## Geometry and path operations (`pathops` feature)

The optional `pathops` feature (alias `ops`) adds `eikogram::pathops`, adapted
from Photocraft's `craft-geom` and `craft-pathops` (craft-libs, MIT OR
Apache-2.0; see `NOTICE`). It is off by default so model-only consumers keep
the crate's zero-dependency footprint. It depends on `kurbo` 0.13, `serde`,
`thiserror`, and the vendored patched `linesweeper` 0.5.0 fork
(`vendor/linesweeper`, MIT OR Apache-2.0).

```rust
use eikogram::pathops::{Cap, Join, PathData, SimplifyOptions, outline_stroke, simplify};
use eikogram::{CoordJoin, PathGeometry, Segment};

let geometry = PathGeometry {
    segments: vec![
        Segment::MoveTo { x: 0.0, y: 0.0 },
        Segment::LineTo { x: 40.0, y: 0.0 },
        Segment::LineTo { x: 40.0, y: 20.0 },
        Segment::LineTo { x: 0.0, y: 20.0 },
        Segment::Close,
    ],
    join: CoordJoin::Tuple,
};
let path = PathData::from_path_geometry(&geometry);
let outlined = outline_stroke(&path, 2.0, Cap::Round, Join::Round, 4.0);
let simplified = simplify(&outlined, 0.01);
let back: PathGeometry = simplified.to_path_geometry();
```

### Model and adapters

`eikogram::pathops::geom` carries the anchor-based editable path model
(`PathData`, `SubPath`, `Anchor`, `AnchorKind`, `FillRule`), the shape
generators (`shapes`), arc-length parameterisation (`ArcPath`), live corners
(`corners::cut_corners`, `path_corners`, `fitted_radii`), shape recognition
(`recognize`), curvature, the projective `Homography`, fill/stroke containment
and hit testing (`hit::fill_contains`, `stroke_contains`,
`distance_to_outline`), and the bounded `flatten`. `PathData` and the
`PathGeometry` segment list convert both ways through `pathops::adapt`
(`PathData::from_path_geometry`, `PathData::to_path_geometry`,
`PathGeometry::to_path_data`, `From` impls); `ArcTo` segments are decomposed
into cubic segments with the SVG arc parameterisation on the way in, and
round-trips emit `LineTo` for retracted handles and `CubicTo` otherwise.

### Operations

- **Booleans** (`boolean`, `try_boolean`, `boolean_n`, `try_boolean_n`,
  `unite_all`, `try_unite_all`, `normalize`, `area`): curve-preserving
  boolean ops (`BoolOp::{Union, Intersect, Difference, Xor}`) over the
  patched `linesweeper` sweep line, with refitted joints, merged collinear
  pieces, kept input anchors and sliver dropping.
- **Pathfinder and Shape Builder** (`pathfinder`, `pathfinder_with`,
  `pathfinder_woven`, `regions`, `region_at`, `merge_regions`,
  `shape_builder`, `shape_builder_with_gap`, `adjacency`): the ten
  Pathfinder operations, all arrangement faces with their sources, woven
  over/under stacks, gap bridging, and the planar map with edge adjacency.
- **Live Paint** (`live_paint`, `live_paint_with_gaps`, `find_gaps`,
  `interior_point`, `shape_builder_with_mixed_lines`).
- **Offset and stroke** (`offset_path`, `try_offset_path`, `outline_stroke`,
  `stroke_region`, `trap_band`, `thinner_than`): positive/negative offset
  with joins and miter limits, stroke outlining through `kurbo::stroke`
  normalised to remove join overlaps, and trap/thickness helpers.
- **Editing** (`simplify`, `simplify_with`, `simplify_part`, `smooth`,
  `remove_redundant_points`, `add_anchor_points`, `average`, `join`,
  `split_into_grid`, `remove_anchor`, `remove_anchors`, `start_nearest`):
  least-squares cubic refitting with corner preservation, smoothing, and
  point cleanup.
- **Cubic fitting** (`fit_cubics`, `fit_cubics_through`).
- **Corners and recognition** (`geom::corners::cut_corners`,
  `geom::recognize::recognize`, `geom::arc::ArcPath`).
- **Add-ons** (`pathops::addons`): keep-shape anchor reduction, cleanup and
  rejoin, path precision tools (trim, extend, dashes, bridge, tangent
  circles, reshape, shared edges), pen helpers, segment reshape, stencil
  bridges.

### Boundaries, not carried, and toolchain notes

- Excluded as editor-only: the grid/pixel `snap` module of `craft-geom` and
  VectorCraft's tool-crate commands (freehand, edit-path and other
  interactive editor tools) are not part of this crate. Text-layout offset
  (text-wrap) is not part of this module.
- Upstream provenance and edits: the port is compiled as an edition-2021
  module of `eikogram` (let chains were rewritten as nested conditions and
  module paths adapted), the `craft_testkit`-based property harness is not
  carried (its integration tests are adapted; eikogram adds its own adapter
  and format-geometry round-trip tests), and `adapt.rs` is new.
- Toolchain: upstream craft-libs declares edition 2024 and `rust-version =
  1.95`; the eikogram crate stays edition 2021 with its existing floors, and
  the port builds on Rust 1.94. The vendored `linesweeper` fork and `kurbo`
  0.13 are edition-2024 crates, so enabling `pathops` has an effective
  toolchain floor of Rust 1.85; the default (model-only) build is unchanged.
  Upstream `craft-libs` also builds against a patched `kurbo` 0.13.1 (two
  zero-tangent fixes in `src/stroke.rs`); this port uses the crates.io
  `kurbo` 0.13.1 unless a workspace patch is added.

## Links

* crates.io: <https://crates.io/crates/eikogram>
* SVG format model: <https://github.com/eikogram/eikogram-svg-rs>
* License: BSD-2-Clause
