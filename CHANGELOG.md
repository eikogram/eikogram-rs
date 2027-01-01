# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Geometry and path operations (`pathops` feature, alias `ops`,
  eikogram/eikogram-rs#11): `eikogram::pathops`, adapted from Photocraft's
  `craft-geom` and `craft-pathops` with MIT/Apache attribution (`NOTICE`,
  `vendor/linesweeper`). Adds the anchor-based `PathData` model with
  `PathData` ↔ `PathGeometry` adapters (converting `ArcTo` through the SVG
  cubic parameterisation), curve-preserving booleans (`boolean`,
  `try_boolean`, `unite_all`, `normalize`, `area`) over the vendored patched
  `linesweeper` 0.5.0 fork, Pathfinder / Shape Builder / Live Paint regions
  and adjacency, offset path and outline stroke, simplify and the editing
  operators, `fit_cubics`, live corners (`cut_corners`), shape recognition
  (`recognize`), `ArcPath`, fill/stroke containment, flattening, and the
  pathops add-ons. The feature is off by default; the default build keeps
  the zero-dependency footprint. Upstream let-chain syntax is rewritten for
  edition 2021; upstream unit tests and integration tests are adapted.

- Enhanced raster tracing (`tracing` feature, eikogram/eikogram-rs#10): the
  craft-trace pipeline ported with MIT/Apache attribution (`NOTICE`,
  `LICENSE-MIT`, `LICENSE-APACHE`). New `TracingMode`, `TracingPalette`,
  `TracingMethod` and `TracingPreset` types and the extended `TracingOptions`
  (`mode`, `palette`, `method`, `colors`, `color_detail`, `threshold`, `noise`,
  `paths`, `corners`, `snap_curves_to_lines`, `shapes`, `strokes`, `fills`,
  `stroke_width`, `swatches`, `ignore_white`) with `with_*` builders:
  quantisation modes (B&W threshold, grayscale k-means, median-cut + Oklab
  k-means, Full Tone, Automatic, Document Library swatches), continuous-tone
  smoothing, noise removal, sub-pixel edge placement with junction-cut shared
  curves, cubic/line/arc/circle fitting, corner restoration, shape recognition
  (ellipses emitted with `ArcTo`), and centre-line strokes. New loud loss codes
  `thresholded`, `grayscale`, `smooth-filter`, `noise-removal` and
  `overlap-flattened`. The default `TracingMode::Exact` pipeline and options
  keep 0.1.x behaviour (claricle default compatibility).

## [0.1.7] — 2027-01-01

### Added

- Text run rasterization in the raster feature when fonts are supplied via
  RasterOptions::with_font/with_fonts: rustybuzz shaping and skrifa outlines,
  Start/Middle/End anchors, AtY/Raised baselines, whole-degree rotation,
  underline/strikeout, face selection by family/weight/italic and colour,
  opacity, groups and clips. Loud loss codes for font substitution, missing
  glyphs, invalid fonts, unsupported layouts and unavailable outlines; the
  text loss remains when no fonts are supplied.

## [0.1.6] — 2027-01-01

### Added

- Raster gradient fills: `FillStyle::Gradient` paints linear and two-circle
  radial gradients through tiny-skia shaders with `ObjectBoundingBox` /
  `UserSpaceOnUse` units, gradient transforms, Pad/Reflect/Repeat spread,
  stop opacity, fill/run opacity, groups and clips; the `gradient-fill`
  loss remains only for invalid or unsupported gradients.

## [0.1.5] — 2026-12-31

### Added

- Raster fidelity: `ClipFromPath` clipping via tiny-skia masks, raster
  pattern and hatch fills, and embedded PNG/JPEG image compositing in the
  `raster` feature; the corresponding loss entries now fire only for
  unsupported or failed cases. Text and gradient fills remain lossy.

## [0.1.4] — 2026-12-31

### Added

- `tracing` feature (off by default): raster-to-vector tracing projection
  `eikogram::tracing::trace(&eikopixel::Surface, &TracingOptions) ->
  (Drawing, LossReport)` and `FromSurface for Drawing`, with deterministic
  colour-region contour tracing, holes, optional simplification/quantisation
  and loud loss codes.

### Other

- Diagnostics-v1 report model folded in behind the `diagnostics` feature (formerly the standalone lens-core crate)
- Release
- Gradient/alpha paint vocabulary behind the gradients feature ([#199](https://github.com/eikogram/eikogram-svg-ruby/pull/199))

### Other

- Gradient/alpha paint vocabulary behind the gradients feature ([#199](https://github.com/eikogram/eikogram-svg-ruby/pull/199))

### Other

- Release
- Claricle-svg + claricle hub + eikogram traits (eikogram/eikogram-svg-ruby#143)
- Publish the vectory-rs crates: versions 0.1.0, release-plz wiring
- Svg-to-eikogram + emf90-parity: the reverse lane's ingest and gates (emf#90)
- Reverse-lane vocabulary; eikogram-to-emf: the VIM to EMF-model lowering (emf#90)
- The VIM, the transformers, and the parity harness

### Other

- Claricle-svg + claricle hub + eikogram traits (eikogram/eikogram-svg-ruby#143)
- Publish the vectory-rs crates: versions 0.1.0, release-plz wiring
- Svg-to-eikogram + emf90-parity: the reverse lane's ingest and gates (emf#90)
- Reverse-lane vocabulary; eikogram-to-emf: the VIM to EMF-model lowering (emf#90)
- The VIM, the transformers, and the parity harness
