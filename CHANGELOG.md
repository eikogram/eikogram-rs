# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
