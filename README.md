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

## Usage

```toml
[dependencies]
eikogram = "0.1"
```

## Links

* crates.io: <https://crates.io/crates/eikogram>
* SVG format model: <https://github.com/eikogram/eikogram-svg-rs>
* License: BSD-2-Clause
