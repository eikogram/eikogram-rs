//! The display-list walk: state, clips, paint, and surface export.

use std::collections::HashMap;

#[cfg(feature = "gradients")]
use crate::Gradient;
use crate::{
    Arrangement, BareRect, ClipShape, Color, Dash, DeviceBrush, DevicePaint, Draw, DrawBody,
    Drawing, Fill, FillStyle, HatchPatternDef, HatchStyle, ImageArrangement, ImageDraw, Item,
    LineCap as ModelLineCap, LineJoin as ModelLineJoin, LossReport, Matrix, PathGeometry,
    PathPaint, Raster, RasterFormat, RasterPatternDef, Stroke, Width,
};
use eikopixel::Surface;
use tiny_skia::{
    Color as SkColor, FillRule, FilterQuality, IntSize, LineCap, LineJoin, Mask, Paint, Path,
    PathBuilder, Pattern, Pixmap, SpreadMode, Stroke as SkStroke, StrokeDash, Transform,
};

use super::geometry;
use super::text::TextEngine;
use super::RasterOptions;

/// A saved canvas state (transform and clip).
struct SavedState {
    ctm: Transform,
    clip: Option<Mask>,
}

/// A fully resolved stroke in the draw's path-coordinate units.
struct StrokeSpec {
    color: Color,
    /// The stroke's alpha in `0..=1` (the stroke opacity multiplied with the
    /// run opacity).
    alpha: f32,
    width: f64,
    dash: Option<Vec<f64>>,
    cap: LineCap,
    join: LineJoin,
    miter_limit: f32,
}

/// A resolved fill: a solid colour, a gradient, or a reference to a defined
/// pattern, with its alpha in `0..=1`.
enum FillSpec {
    Solid {
        color: Color,
        alpha: f32,
    },
    #[cfg(feature = "gradients")]
    Gradient {
        gradient: Gradient,
        alpha: f32,
    },
    RasterPattern {
        id: String,
        alpha: f32,
    },
    Hatch {
        id: String,
        alpha: f32,
    },
}

impl FillSpec {
    fn alpha(&self) -> f32 {
        match self {
            FillSpec::Solid { alpha, .. }
            | FillSpec::RasterPattern { alpha, .. }
            | FillSpec::Hatch { alpha, .. } => *alpha,
            #[cfg(feature = "gradients")]
            FillSpec::Gradient { alpha, .. } => *alpha,
        }
    }

    fn alpha_mut(&mut self) -> &mut f32 {
        match self {
            FillSpec::Solid { alpha, .. }
            | FillSpec::RasterPattern { alpha, .. }
            | FillSpec::Hatch { alpha, .. } => alpha,
            #[cfg(feature = "gradients")]
            FillSpec::Gradient { alpha, .. } => alpha,
        }
    }
}

/// A decoded raster payload: its pixel dimensions and premultiplied RGBA-8
/// bytes, ready for a tiny-skia pixmap.
struct DecodedImage {
    width: u32,
    height: u32,
    premultiplied: Vec<u8>,
}

/// A defined raster pattern: its tile size in path coordinates plus the
/// decoded tile (or the reason it cannot be decoded, reported only when a
/// fill references it).
struct RasterPatternEntry {
    tile_width: f64,
    tile_height: f64,
    decoded: Result<DecodedImage, String>,
}

/// The current drawing path that a [`Item::ClipFromPath`] selects: the path
/// and the transform that takes it to pixels, captured when it was drawn.
struct CurrentPath {
    path: Path,
    transform: Transform,
}

struct Renderer<'a> {
    pixmap: Pixmap,
    width: u32,
    height: u32,
    canvas_scale: f64,
    /// The current transform from record device coordinates to pixels
    /// (base pixel scale, preamble, and open transform groups).
    ctm: Transform,
    /// The current canvas clip region, if any clip is active.
    clip: Option<Mask>,
    stack: Vec<SavedState>,
    clip_defs: HashMap<u32, PathGeometry>,
    /// The most recent drawn path, in its own coordinates plus the transform
    /// that takes it to pixels (`ClipFromPath` selects it as the clip).
    current_path: Option<CurrentPath>,
    /// Defined raster patterns, keyed by their numeric definition id.
    raster_patterns: HashMap<u32, RasterPatternEntry>,
    /// Defined hatch patterns, keyed by their definition id.
    hatches: HashMap<String, HatchPatternDef>,
    /// The clip bracket of the currently open joined-run chain.
    scope_clip: Option<Mask>,
    /// The supplied fonts, parsed for face selection.
    text: TextEngine<'a>,
    losses: LossReport,
}

pub(crate) fn render(drawing: &Drawing, options: &RasterOptions) -> Result<Surface, LossReport> {
    let canvas = &drawing.canvas;
    if !options.scale.is_finite() || options.scale <= 0.0 {
        return Err(LossReport::loss(
            "invalid-options",
            format!(
                "raster scale must be finite and positive, got {}",
                options.scale
            ),
        ));
    }
    if canvas.scale == 0 {
        return Err(LossReport::loss(
            "invalid-canvas",
            "canvas device scale is zero",
        ));
    }
    let pixel_width = canvas.width * options.scale;
    let pixel_height = canvas.height * options.scale;
    if !pixel_width.is_finite()
        || !pixel_height.is_finite()
        || pixel_width <= 0.0
        || pixel_height <= 0.0
    {
        return Err(LossReport::loss(
            "invalid-canvas",
            format!(
                "canvas {}x{} at scale {} has no raster extent",
                canvas.width, canvas.height, options.scale
            ),
        ));
    }
    let Some(width) = whole_pixels(pixel_width) else {
        return Err(LossReport::loss(
            "invalid-canvas",
            format!("canvas width {pixel_width} does not fit a surface"),
        ));
    };
    let Some(height) = whole_pixels(pixel_height) else {
        return Err(LossReport::loss(
            "invalid-canvas",
            format!("canvas height {pixel_height} does not fit a surface"),
        ));
    };
    let Some(mut pixmap) = Pixmap::new(width, height) else {
        return Err(LossReport::loss(
            "invalid-canvas",
            format!("cannot allocate a {width}x{height} pixel surface"),
        ));
    };
    if let Some(background) = options.background {
        pixmap.fill(SkColor::from_rgba8(
            background[0],
            background[1],
            background[2],
            background[3],
        ));
    }

    let canvas_scale = canvas.scale as f64;
    let pixels_per_device = options.scale / canvas_scale;
    let base = Transform::from_scale(pixels_per_device as f32, pixels_per_device as f32);
    // The preamble anchor is in drawing user units: scale it into device
    // units so the base transform maps it to pixels.
    let preamble = Transform::from_translate(
        (canvas.preamble.tx * canvas_scale) as f32,
        (canvas.preamble.ty * canvas_scale) as f32,
    );
    let mut losses = LossReport::faithful();
    let text = TextEngine::new(options, &mut losses);
    let mut renderer = Renderer {
        pixmap,
        width,
        height,
        canvas_scale,
        ctm: base.pre_concat(preamble),
        clip: None,
        stack: Vec::new(),
        clip_defs: HashMap::new(),
        current_path: None,
        raster_patterns: HashMap::new(),
        hatches: HashMap::new(),
        scope_clip: None,
        text,
        losses,
    };
    renderer.run(&drawing.items);

    if !renderer.losses.is_faithful() {
        return Err(renderer.losses);
    }
    let pixels = renderer.pixmap.take_demultiplied();
    Surface::from_rgba8(width, height, pixels).map_err(lift_surface_loss)
}

/// Lifts an `eikopixel::LossReport` into the eikogram loss vocabulary.
fn lift_surface_loss(loss: eikopixel::LossReport) -> LossReport {
    let mut report = LossReport::faithful();
    for message in loss.into_losses() {
        report.push("surface-export", message);
    }
    report
}

/// Rounds a pixel extent up to whole pixels, snapping floating-point noise
/// near an integer down to that integer.
fn whole_pixels(extent: f64) -> Option<u32> {
    let rounded = (extent - 1e-6).ceil();
    if !rounded.is_finite() || rounded < 1.0 || rounded > f64::from(u32::MAX) {
        return None;
    }
    Some(rounded as u32)
}

pub(super) fn matrix_transform(matrix: &Matrix) -> Transform {
    // The model is a row-vector matrix: x' = m11*x + m21*y + dx,
    // y' = m12*x + m22*y + dy — matching tiny-skia's from_row(sx, ky, kx, sy, tx, ty).
    Transform::from_row(
        matrix.m11 as f32,
        matrix.m12 as f32,
        matrix.m21 as f32,
        matrix.m22 as f32,
        matrix.dx as f32,
        matrix.dy as f32,
    )
}

impl Renderer<'_> {
    fn loss(&mut self, code: &str, detail: impl Into<String>) {
        self.losses.push(code, detail);
    }

    fn push_state(&mut self) {
        self.stack.push(SavedState {
            ctm: self.ctm,
            clip: self.clip.clone(),
        });
    }

    fn pop_state(&mut self, item: &str) {
        match self.stack.pop() {
            Some(state) => {
                self.ctm = state.ctm;
                self.clip = state.clip;
            }
            None => self.loss(
                "unbalanced-state",
                format!("{item} with no matching state push"),
            ),
        }
    }

    fn run(&mut self, items: &[Item]) {
        for item in items {
            match item {
                Item::GroupOpen { transform } => {
                    self.push_state();
                    self.ctm = self.ctm.pre_concat(matrix_transform(transform));
                }
                Item::GroupClose => self.pop_state("GroupClose"),
                Item::StatePush => self.push_state(),
                Item::StatePop => self.pop_state("StatePop"),
                Item::DefineClip(def) => {
                    let geometry = match &def.shape {
                        ClipShape::Bounds(geometry) | ClipShape::Path(geometry) => geometry,
                    };
                    self.clip_defs.insert(def.id, geometry.clone());
                }
                Item::DefineRasterPattern(def) => {
                    self.raster_patterns
                        .insert(def.id, define_raster_pattern(def));
                }
                Item::DefineHatchPattern(def) => {
                    self.hatches.insert(def.id.clone(), def.clone());
                }
                Item::ClipRectangle(rect) => {
                    let path = geometry::rect_path(*rect);
                    self.intersect_clip(path.as_ref(), self.ctm);
                }
                Item::ClipReset => {
                    self.clip = None;
                }
                Item::ClipFromPath => {
                    // The current drawing path is the most recent drawn path;
                    // clip subsequent painting to it, intersected with the
                    // existing clip. It keeps the transform it was drawn
                    // under, so an enclosing group's transform is honoured
                    // even if the group is closed afterwards.
                    match &self.current_path {
                        Some(current) => {
                            let path = current.path.clone();
                            let transform = current.transform;
                            self.intersect_clip(Some(&path), transform);
                        }
                        None => self.loss(
                            "clip-from-path",
                            "ClipFromPath has no current drawing path; canvas clip left unchanged",
                        ),
                    }
                }
                Item::Draw(draw) => self.draw(draw),
            }
            // A joined clip-bracket chain covers only directly adjacent
            // draws; any other item ends it.
            if !matches!(item, Item::Draw(_)) {
                self.scope_clip = None;
            }
        }
    }

    /// Builds a full-surface mask holding `path` transformed into pixels; an
    /// absent path is the empty clip region (blocks every pixel).
    fn clip_mask(&self, path: Option<&Path>, transform: Transform) -> Mask {
        let mut mask = Mask::new(self.width, self.height).expect("mask matches the pixmap");
        if let Some(path) = path {
            mask.fill_path(path, FillRule::Winding, true, transform);
        }
        mask
    }

    /// Intersects the current canvas clip with a path under `transform`.
    fn intersect_clip(&mut self, path: Option<&Path>, transform: Transform) {
        match &mut self.clip {
            Some(mask) => match path {
                Some(path) => mask.intersect_path(path, FillRule::Winding, true, transform),
                None => mask.clear(),
            },
            None => self.clip = Some(self.clip_mask(path, transform)),
        }
    }

    fn draw(&mut self, draw: &Draw) {
        // The clip-bracket scope: a bracket opens a scope that stays open
        // across the following joined runs (`clip_join`).
        let scope_clip = if draw.clip_join {
            match &self.scope_clip {
                Some(mask) => Some(mask.clone()),
                None => {
                    self.loss("clip-join", "clip_join draw has no preceding clip bracket");
                    None
                }
            }
        } else if let Some(rect) = draw.clip_bracket {
            let path = geometry::rect_path(rect);
            let mask = self.clip_mask(path.as_ref(), self.ctm);
            self.scope_clip = Some(mask.clone());
            Some(mask)
        } else {
            self.scope_clip = None;
            None
        };

        // The path's coordinate space and the transform that takes it to
        // pixels: record coordinates are drawing user units scaled by the
        // run's device scale (the canvas scale unless a finer override).
        let canvas_scale = self.canvas_scale;
        let mut run_scale = match draw.scale {
            Some(0) => {
                self.loss(
                    "draw-scale",
                    "draw scale override is zero; canvas scale used",
                );
                canvas_scale
            }
            Some(scale) => scale as f64,
            None => canvas_scale,
        };

        // A fully transparent run paints nothing: skip it before paint
        // resolution rather than recording an opacity-compositing loss.
        #[cfg(feature = "gradients")]
        if clamp_alpha(draw.paint.opacity) == 0.0 {
            return;
        }

        if let DrawBody::Image(image) = &draw.body {
            let transform = self.run_transform(draw, run_scale);
            let mask = self.compose_run_mask(draw, scope_clip);
            self.paint_image(draw, image, transform, mask.as_ref());
            return;
        }

        // Resolve the body into a path in its own coordinate space.
        let mut bare_fill = None;
        let path = match &draw.body {
            DrawBody::Shape(shape) => geometry::shape_path(shape.kind),
            DrawBody::Path(path_draw) => geometry::path_draw(path_draw),
            DrawBody::Text(text) => {
                let transform = self.run_transform(draw, run_scale);
                let mask = self.compose_run_mask(draw, scope_clip);
                self.paint_text(draw, text, transform, mask.as_ref());
                return;
            }
            DrawBody::Image(_) => return,
            DrawBody::BareRect(rect) => match bare_rect(rect) {
                Some((rect_path, color)) => {
                    // BareRect attribute values are user-space text.
                    run_scale = 1.0;
                    bare_fill = Some(color);
                    Some(rect_path)
                }
                None => {
                    self.loss(
                        "bare-rect",
                        "provenance rectangle attributes could not be parsed",
                    );
                    return;
                }
            },
        };
        let Some(path) = path else {
            // Degenerate or empty geometry renders nothing.
            return;
        };

        let transform = self.run_transform(draw, run_scale);
        // Remember this run's path as the current drawing path: a following
        // `ClipFromPath` selects it.
        self.current_path = Some(CurrentPath {
            path: path.clone(),
            transform,
        });

        // Resolve the paint. A drawing carries its paint either in the
        // normalized `PathPaint` (EMF projections, hand-built drawings) or
        // in the resolved `DevicePaint` (the SVG ingest populates only the
        // device paint and leaves `PathPaint` empty).
        let fill_enabled = !matches!(draw.arrangement, Arrangement::ContourOpen { .. });
        let model_paint =
            draw.paint.fill.is_some() || draw.paint.stroke.is_some() || draw.paint.stroke_from_fill;
        let (mut fill_spec, mut stroke_spec) = if model_paint {
            resolve_model_paint(&draw.paint, fill_enabled, run_scale, &mut self.losses)
        } else if let Some(device_paint) = &draw.device_paint {
            resolve_device_paint(
                device_paint,
                fill_enabled,
                run_scale,
                canvas_scale,
                &mut self.losses,
            )
        } else {
            (None, None)
        };
        // The run's overall opacity multiplies both paints. When both are
        // painted, the element-level compositing differs from applying the
        // alpha to each paint separately (the overlap region composits
        // twice); that discrepancy is recorded rather than silently
        // approximated.
        #[cfg(feature = "gradients")]
        let run_opacity = clamp_alpha(draw.paint.opacity);
        #[cfg(feature = "gradients")]
        if run_opacity < 1.0 {
            if fill_spec.is_some() && stroke_spec.is_some() {
                self.loss(
                    "paint-opacity",
                    "run opacity with both fill and stroke is applied per paint, \
                     not as a composited layer",
                );
            }
            if let Some(fill) = &mut fill_spec {
                *fill.alpha_mut() = clamp_alpha(fill.alpha() * run_opacity);
            }
            if let Some(stroke) = &mut stroke_spec {
                stroke.alpha = clamp_alpha(stroke.alpha * run_opacity);
            }
        }
        if let Some(color) = bare_fill {
            fill_spec = Some(FillSpec::Solid { color, alpha: 1.0 });
            stroke_spec = None;
        }

        // Compose the mask for this run: the canvas clip, the joined clip
        // scope, and the run's own clip reference.
        let mask = self.compose_run_mask(draw, scope_clip);

        if let Some(fill) = fill_spec {
            self.paint_fill(&fill, &path, transform, mask.as_ref());
        }

        if let Some(spec) = stroke_spec {
            if let Some(stroke) = build_stroke(&spec, &mut self.losses) {
                let mut paint = Paint::default();
                paint.set_color(SkColor::from_rgba8(
                    spec.color.red,
                    spec.color.green,
                    spec.color.blue,
                    alpha_byte(spec.alpha),
                ));
                paint.anti_alias = true;
                self.pixmap
                    .stroke_path(&path, &paint, &stroke, transform, mask.as_ref());
            }
        }
    }

    /// Paints a text run: lays out its glyph and decoration path in the
    /// run's anchor-local frame, then fills it with the run colour through
    /// the run's transform, clip mask, and paint opacity.
    fn paint_text(
        &mut self,
        draw: &Draw,
        text: &crate::TextDraw,
        transform: Transform,
        mask: Option<&Mask>,
    ) {
        let Some(layout) = self.text.layout(text, &mut self.losses) else {
            return;
        };
        #[cfg(feature = "gradients")]
        let alpha = {
            let mut alpha = 1.0_f32;
            if let Some(fill) = &draw.paint.fill {
                alpha = clamp_alpha(alpha * fill_opacity(fill));
            }
            clamp_alpha(alpha * draw.paint.opacity)
        };
        #[cfg(not(feature = "gradients"))]
        let alpha = {
            let _ = draw;
            1.0_f32
        };
        let mut paint = Paint::default();
        paint.set_color(SkColor::from_rgba8(
            text.color.red,
            text.color.green,
            text.color.blue,
            alpha_byte(alpha),
        ));
        paint.anti_alias = true;
        let transform = transform.pre_concat(layout.transform);
        self.pixmap
            .fill_path(&layout.path, &paint, FillRule::Winding, transform, mask);
    }

    /// The run's own transform: record units -> canvas device units
    /// (run-scale correction, viewport origin), then its world transform,
    /// composed with the current CTM.
    fn run_transform(&self, draw: &Draw, run_scale: f64) -> Transform {
        let scale = self.canvas_scale / run_scale;
        let (origin_x, origin_y) = draw
            .origin
            .map(|origin| {
                (
                    origin.x as f64 * self.canvas_scale,
                    origin.y as f64 * self.canvas_scale,
                )
            })
            .unwrap_or((0.0, 0.0));
        let mut draw_transform = Transform::from_row(
            scale as f32,
            0.0,
            0.0,
            scale as f32,
            origin_x as f32,
            origin_y as f32,
        );
        if let Some(world) = &draw.world_transform {
            draw_transform = draw_transform.pre_concat(matrix_transform(world));
        }
        self.ctm.pre_concat(draw_transform)
    }

    /// Composes the mask for a run: the canvas clip, the joined clip scope,
    /// and the run's own clip reference.
    fn compose_run_mask(&mut self, draw: &Draw, scope_clip: Option<Mask>) -> Option<Mask> {
        let mut mask = self.clip.clone();
        if let Some(scope) = scope_clip {
            mask = combine_masks(mask, scope);
        }
        if let Some(clip_id) = draw.paint.clip {
            match self.clip_defs.get(&clip_id).cloned() {
                Some(geometry) => {
                    let clip_path = geometry::geometry_path(&geometry);
                    let extra = self.clip_mask(clip_path.as_ref(), self.ctm);
                    mask = combine_masks(mask, extra);
                }
                None => self.loss(
                    "clip-reference",
                    format!("clip id {clip_id} is not defined"),
                ),
            }
        }
        mask
    }

    /// Paints a resolved fill: a solid colour, a gradient, a tiled raster
    /// pattern, or a hatched pattern, all through the run's clip mask.
    fn paint_fill(
        &mut self,
        fill: &FillSpec,
        path: &Path,
        transform: Transform,
        mask: Option<&Mask>,
    ) {
        match fill {
            FillSpec::Solid { color, alpha } => {
                let mut paint = Paint::default();
                paint.set_color(SkColor::from_rgba8(
                    color.red,
                    color.green,
                    color.blue,
                    alpha_byte(*alpha),
                ));
                paint.anti_alias = true;
                self.pixmap
                    .fill_path(path, &paint, FillRule::Winding, transform, mask);
            }
            #[cfg(feature = "gradients")]
            FillSpec::Gradient { gradient, alpha } => {
                self.paint_gradient(gradient, *alpha, path, transform, mask);
            }
            FillSpec::RasterPattern { id, alpha } => {
                self.paint_raster_pattern(id, *alpha, path, transform, mask);
            }
            FillSpec::Hatch { id, alpha } => {
                self.paint_hatch(id, *alpha, path, transform, mask);
            }
        }
    }

    /// Paints a gradient fill through a tiny-skia gradient shader; the
    /// shader transform maps gradient coordinates into the path's own
    /// coordinate space (tiny-skia post-concatenates the run transform).
    /// A gradient that cannot be lowered is recorded as a `gradient-fill`
    /// loss; a degenerate bounding box paints nothing.
    #[cfg(feature = "gradients")]
    fn paint_gradient(
        &mut self,
        gradient: &Gradient,
        alpha: f32,
        path: &Path,
        transform: Transform,
        mask: Option<&Mask>,
    ) {
        match super::gradient::shader(gradient, path) {
            Ok(Some(mut shader)) => {
                shader.apply_opacity(clamp_alpha(alpha));
                let paint = Paint {
                    shader,
                    anti_alias: true,
                    ..Paint::default()
                };
                self.pixmap
                    .fill_path(path, &paint, FillRule::Winding, transform, mask);
            }
            Ok(None) => {}
            Err(detail) => self.loss("gradient-fill", detail),
        }
    }

    /// Resolves a pattern reference string against the defined raster
    /// patterns: first as a plain numeric id, then by the first embedded
    /// digit run (`img-<id>-ref`, `cgm-pattern-<id>`).
    fn raster_pattern_id(&self, reference: &str) -> Option<u32> {
        if let Ok(id) = reference.trim().parse::<u32>() {
            if self.raster_patterns.contains_key(&id) {
                return Some(id);
            }
        }
        for run in reference.split(|c: char| !c.is_ascii_digit()) {
            if run.is_empty() {
                continue;
            }
            if let Ok(id) = run.parse::<u32>() {
                if self.raster_patterns.contains_key(&id) {
                    return Some(id);
                }
            }
        }
        None
    }

    /// Paints a fill through a defined raster pattern: the decoded tile is
    /// repeated in the path's coordinate space, with the tile grid anchored
    /// at the path's bounding-box origin, and transformed to pixels by the
    /// run's transform (the shader is nearest-neighbour and unbounded
    /// repetition).
    fn paint_raster_pattern(
        &mut self,
        reference: &str,
        alpha: f32,
        path: &Path,
        transform: Transform,
        mask: Option<&Mask>,
    ) {
        let Some(id) = self.raster_pattern_id(reference) else {
            self.loss(
                "pattern-fill",
                format!("pattern fill {reference:?} has no raster pattern definition"),
            );
            return;
        };
        let failure = self
            .raster_patterns
            .get(&id)
            .and_then(|entry| entry.decoded.as_ref().err().cloned());
        if let Some(message) = failure {
            self.loss(
                "pattern-fill",
                format!("pattern fill {reference:?} is not renderable: {message}"),
            );
            return;
        }
        let (tile_width, tile_height, pixmap) = {
            let Some(entry) = self.raster_patterns.get(&id) else {
                return;
            };
            let Ok(decoded) = &entry.decoded else {
                return;
            };
            let Some(size) = IntSize::from_wh(decoded.width, decoded.height) else {
                return;
            };
            let Some(pixmap) = Pixmap::from_vec(decoded.premultiplied.clone(), size) else {
                return;
            };
            (entry.tile_width, entry.tile_height, pixmap)
        };
        let bounds = path.bounds();
        // tiny-skia concatenates the fill's path transform onto the shader
        // transform when it is not the identity, so the shader transform is
        // expressed in the path's own coordinates: tile source pixel ->
        // path coordinate (translated to the bounds origin). For an identity
        // fill transform this is also the pixel mapping.
        let pattern_transform = Transform::from_translate(bounds.left(), bounds.top()).pre_concat(
            Transform::from_scale(
                (tile_width / f64::from(pixmap.width())) as f32,
                (tile_height / f64::from(pixmap.height())) as f32,
            ),
        );
        let paint = Paint {
            shader: Pattern::new(
                pixmap.as_ref(),
                SpreadMode::Repeat,
                FilterQuality::Nearest,
                clamp_alpha(alpha),
                pattern_transform,
            ),
            anti_alias: true,
            ..Paint::default()
        };
        self.pixmap
            .fill_path(path, &paint, FillRule::Winding, transform, mask);
    }

    /// Paints a fill through a defined hatch pattern: the optional
    /// background fills the path, and the hatch lines are stroked within the
    /// path's shape mask.
    fn paint_hatch(
        &mut self,
        reference: &str,
        alpha: f32,
        path: &Path,
        transform: Transform,
        mask: Option<&Mask>,
    ) {
        let Some(def) = self.hatches.get(reference).cloned() else {
            self.loss(
                "hatch-fill",
                format!("hatch fill {reference:?} has no hatch pattern definition"),
            );
            return;
        };
        let alpha = clamp_alpha(alpha);
        if let Some(background) = def.background {
            let mut paint = Paint::default();
            paint.set_color(SkColor::from_rgba8(
                background.red,
                background.green,
                background.blue,
                alpha_byte(alpha),
            ));
            paint.anti_alias = true;
            self.pixmap
                .fill_path(path, &paint, FillRule::Winding, transform, mask);
        }
        let Some(lines) = hatch_lines(def.style, path.bounds()) else {
            return;
        };
        // The hatch lines are stroked, so clip them to the shape itself (in
        // addition to the run's clip mask).
        let shape_mask = self.clip_mask(Some(path), transform);
        let line_mask = combine_masks(mask.cloned(), shape_mask);
        let mut paint = Paint::default();
        paint.set_color(SkColor::from_rgba8(
            def.foreground.red,
            def.foreground.green,
            def.foreground.blue,
            alpha_byte(alpha),
        ));
        paint.anti_alias = true;
        let stroke = SkStroke {
            width: HATCH_LINE_WIDTH as f32,
            miter_limit: 4.0,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            dash: None,
        };
        self.pixmap
            .stroke_path(&lines, &paint, &stroke, transform, line_mask.as_ref());
    }

    /// Decodes and composites an embedded image into its placement rectangle.
    fn paint_image(
        &mut self,
        draw: &Draw,
        image: &ImageDraw,
        transform: Transform,
        mask: Option<&Mask>,
    ) {
        let kind = match image.raster.format {
            RasterFormat::Png => "PNG",
            RasterFormat::Jpeg { .. } => "JPEG",
        };
        let _ = draw;
        let decoded = match decode_raster(&image.raster) {
            Ok(decoded) => decoded,
            Err(message) => {
                self.loss(
                    "image",
                    format!("embedded {kind} image could not be decoded: {message}"),
                );
                return;
            }
        };
        let (mut x, mut y, mut width, mut height) = image_rect(&image.arrangement);
        if ![x, y, width, height].iter().all(|value| value.is_finite()) {
            self.loss("image", "embedded image placement is not finite");
            return;
        }
        if width < 0.0 {
            x += width;
            width = -width;
        }
        if height < 0.0 {
            y += height;
            height = -height;
        }
        if width <= 0.0 || height <= 0.0 {
            // Degenerate placement renders nothing.
            return;
        }
        let Some(rect_path) = geometry::rect_path_f64(x, y, x + width, y + height) else {
            return;
        };
        let image_width = f64::from(decoded.width);
        let image_height = f64::from(decoded.height);
        let Some(size) = IntSize::from_wh(decoded.width, decoded.height) else {
            return;
        };
        let Some(pixmap) = Pixmap::from_vec(decoded.premultiplied, size) else {
            return;
        };
        #[cfg(feature = "gradients")]
        let opacity = clamp_alpha(draw.paint.opacity);
        #[cfg(not(feature = "gradients"))]
        let opacity = 1.0_f32;
        // As with raster patterns, the shader transform is in the path's
        // own coordinates (tiny-skia concatenates the path transform).
        let pattern_transform = Transform::from_translate(x as f32, y as f32).pre_concat(
            Transform::from_scale((width / image_width) as f32, (height / image_height) as f32),
        );
        let paint = Paint {
            shader: Pattern::new(
                pixmap.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Nearest,
                opacity,
                pattern_transform,
            ),
            anti_alias: true,
            ..Paint::default()
        };
        self.pixmap
            .fill_path(&rect_path, &paint, FillRule::Winding, transform, mask);
    }
}

/// The hatch tile's side length in path coordinates: the GDI hatch brush's
/// 8x8 cell (the reference hatch families are the six HS_* styles).
const HATCH_TILE: f64 = 8.0;

/// The hatch line width in path coordinates.
const HATCH_LINE_WIDTH: f64 = 1.0;

/// Builds the hatch line path for a hatch style within `bounds`. Lines are
/// laid on an 8-unit tile grid anchored at the bounds' top-left corner; a
/// one-unit stroke centred half a unit into the tile covers whole pixels on
/// the axis-aligned styles. Diagonal lines follow the GDI hatch orientation:
/// `ForwardDiagonal` runs downward left-to-right, `BackDiagonal` upward
/// left-to-right.
fn hatch_lines(style: HatchStyle, bounds: tiny_skia::Rect) -> Option<Path> {
    let left = f64::from(bounds.left());
    let top = f64::from(bounds.top());
    let right = f64::from(bounds.right());
    let bottom = f64::from(bounds.bottom());
    if !(right > left && bottom > top) {
        return None;
    }
    let mut builder = PathBuilder::new();
    let mut emitted = false;
    let mut add_line = |x0: f64, y0: f64, x1: f64, y1: f64| {
        if (x1 - x0).abs() > 1e-9 || (y1 - y0).abs() > 1e-9 {
            builder.move_to(x0 as f32, y0 as f32);
            builder.line_to(x1 as f32, y1 as f32);
            emitted = true;
        }
    };
    let margin = HATCH_TILE;
    let horizontal = matches!(style, HatchStyle::Horizontal | HatchStyle::Cross);
    let vertical = matches!(style, HatchStyle::Vertical | HatchStyle::Cross);
    let forward = matches!(
        style,
        HatchStyle::ForwardDiagonal | HatchStyle::DiagonalCross
    );
    let back = matches!(style, HatchStyle::BackDiagonal | HatchStyle::DiagonalCross);
    if horizontal {
        let mut y = top + 0.5;
        while y < bottom {
            add_line(left - margin, y, right + margin, y);
            y += HATCH_TILE;
        }
    }
    if vertical {
        let mut x = left + 0.5;
        while x < right {
            add_line(x, top - margin, x, bottom + margin);
            x += HATCH_TILE;
        }
    }
    if forward {
        // y - x = c, with c = (top - left) + 8k.
        let base = top - left;
        let k_min = (((top - right - base) / HATCH_TILE).floor() as i64) - 1;
        let k_max = (((bottom - left - base) / HATCH_TILE).ceil() as i64) + 1;
        for k in k_min..=k_max {
            let c = base + HATCH_TILE * k as f64;
            let x0 = left.max(top - c);
            let x1 = right.min(bottom - c);
            if x1 > x0 {
                add_line(x0, x0 + c, x1, x1 + c);
            }
        }
    }
    if back {
        // y + x = c, with c = (left + top) + 8k.
        let base = left + top;
        let k_min = (((left + top - base) / HATCH_TILE).floor() as i64) - 1;
        let k_max = (((right + bottom - base) / HATCH_TILE).ceil() as i64) + 1;
        for k in k_min..=k_max {
            let c = base + HATCH_TILE * k as f64;
            let x0 = left.max(c - bottom);
            let x1 = right.min(c - top);
            if x1 > x0 {
                add_line(x0, c - x0, x1, c - x1);
            }
        }
    }
    if !emitted {
        return None;
    }
    builder.finish()
}

/// Pre-decodes a raster pattern definition: its tile size is the declared
/// pixel extent, and its tile image is decoded once here so a fill using it
/// does not repeat the work.
fn define_raster_pattern(def: &RasterPatternDef) -> RasterPatternEntry {
    if def.width <= 0 || def.height <= 0 {
        return RasterPatternEntry {
            tile_width: 0.0,
            tile_height: 0.0,
            decoded: Err(format!(
                "tile dimensions {}x{} are not positive",
                def.width, def.height
            )),
        };
    }
    RasterPatternEntry {
        tile_width: def.width as f64,
        tile_height: def.height as f64,
        decoded: decode_raster(&def.raster),
    }
}

/// Decodes a [`Raster`] payload into premultiplied RGBA-8 pixels.
fn decode_raster(raster: &Raster) -> Result<DecodedImage, String> {
    let (width, height, rgba) = match &raster.format {
        RasterFormat::Png => decode_png(&raster.payload)?,
        RasterFormat::Jpeg { .. } => decode_jpeg(&raster.payload)?,
    };
    Ok(DecodedImage {
        width,
        height,
        premultiplied: premultiply(&rgba),
    })
}

fn decode_png(payload: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let png = eikopixel_png::Png::decode(payload)
        .map_err(|error| format!("PNG decode failed: {error}"))?;
    let surface = eikopixel_png::surface::surface(&png)
        .map_err(|error| format!("PNG pixel decode failed: {error}"))?;
    Ok((surface.width, surface.height, surface.rgba))
}

fn decode_jpeg(payload: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;

    let mut decoder = zune_jpeg::JpegDecoder::new(ZCursor::new(payload));
    let options = decoder.options().jpeg_set_out_colorspace(ColorSpace::RGB);
    decoder.set_options(options);
    let pixels = decoder
        .decode()
        .map_err(|error| format!("JPEG decode failed: {error}"))?;
    let (width, height) = decoder
        .dimensions()
        .ok_or_else(|| "JPEG carries no dimensions".to_string())?;
    let width = u32::try_from(width).map_err(|_| "JPEG width does not fit u32".to_string())?;
    let height = u32::try_from(height).map_err(|_| "JPEG height does not fit u32".to_string())?;
    let channels = match decoder.output_colorspace() {
        Some(ColorSpace::RGB) => 3,
        Some(ColorSpace::RGBA) => 4,
        Some(ColorSpace::Luma) => 1,
        other => return Err(format!("JPEG output colours {other:?} are not supported")),
    };
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|count| count.checked_mul(channels))
        .ok_or_else(|| "JPEG pixel count overflows".to_string())?;
    if pixels.len() != expected {
        return Err(format!(
            "JPEG decoded {} bytes, expected {expected}",
            pixels.len()
        ));
    }
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    match channels {
        4 => rgba = pixels,
        3 => {
            for pixel in pixels.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        _ => {
            for value in pixels {
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
        }
    }
    Ok((width, height, rgba))
}

/// Converts straight-alpha RGBA-8 pixel bytes to tiny-skia's premultiplied
/// layout.
fn premultiply(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for pixel in rgba.as_chunks::<4>().0 {
        let alpha = u32::from(pixel[3]);
        let channel = |value: u8| -> u8 { ((u32::from(value) * alpha + 127) / 255) as u8 };
        out.extend_from_slice(&[
            channel(pixel[0]),
            channel(pixel[1]),
            channel(pixel[2]),
            pixel[3],
        ]);
    }
    out
}

/// The placement rectangle of an embedded image arrangement, in the draw's
/// coordinate space (negative extents are normalised by the painter).
fn image_rect(arrangement: &ImageArrangement) -> (f64, f64, f64, f64) {
    match arrangement {
        ImageArrangement::Calibrated {
            width,
            height,
            x,
            y,
        } => (*x, *y, *width, *height),
        ImageArrangement::Placed {
            x,
            y,
            width,
            height,
        } => (*x, *y, *width, *height),
        ImageArrangement::BodyBounds {
            x,
            y,
            width,
            height,
        } => (*x as f64, *y, *width as f64, *height as f64),
        ImageArrangement::Device {
            destination,
            extent,
            ..
        } => (
            destination.x as f64,
            destination.y as f64,
            extent.x as f64,
            extent.y as f64,
        ),
    }
}

/// Combines two clip masks by multiplying their coverage bytes.
fn combine_masks(base: Option<Mask>, extra: Mask) -> Option<Mask> {
    match base {
        Some(mut base) => {
            for (a, b) in base.data_mut().iter_mut().zip(extra.data()) {
                let product = u32::from(*a) * u32::from(*b) + 128;
                *a = ((product + (product >> 8)) >> 8) as u8;
            }
            Some(base)
        }
        None => Some(extra),
    }
}

/// Resolves paint from the normalized [`PathPaint`] vocabulary.
fn resolve_model_paint(
    paint: &PathPaint,
    fill_enabled: bool,
    run_scale: f64,
    losses: &mut LossReport,
) -> (Option<FillSpec>, Option<StrokeSpec>) {
    let mut fill_spec = None;
    if fill_enabled {
        if let Some(fill) = &paint.fill {
            match &fill.style {
                FillStyle::None => {}
                FillStyle::Solid { color } => {
                    fill_spec = Some(FillSpec::Solid {
                        color: *color,
                        alpha: clamp_alpha(fill_opacity(fill)),
                    });
                }
                #[cfg(feature = "gradients")]
                FillStyle::Gradient(gradient) => {
                    fill_spec = Some(FillSpec::Gradient {
                        gradient: gradient.clone(),
                        alpha: clamp_alpha(fill_opacity(fill)),
                    });
                }
                FillStyle::PatternRef { id } => {
                    fill_spec = Some(FillSpec::RasterPattern {
                        id: id.clone(),
                        alpha: clamp_alpha(fill_opacity(fill)),
                    });
                }
                FillStyle::HatchRef { id } => {
                    fill_spec = Some(FillSpec::Hatch {
                        id: id.clone(),
                        alpha: clamp_alpha(fill_opacity(fill)),
                    });
                }
            }
        }
    }

    let mut stroke = None;
    match &paint.stroke {
        None => {
            if paint.stroke_from_fill {
                match &fill_spec {
                    Some(FillSpec::Solid { color, alpha }) => {
                        stroke = Some(StrokeSpec {
                            color: *color,
                            alpha: *alpha,
                            width: run_scale,
                            dash: None,
                            cap: LineCap::Butt,
                            join: LineJoin::Miter,
                            miter_limit: 4.0,
                        });
                    }
                    _ => losses.push(
                        "stroke-from-fill",
                        "stroke_from_fill is set without a solid fill colour",
                    ),
                }
            }
        }
        Some(Stroke::NoneWithZeroWidth) => {}
        Some(Stroke::FromFill { color }) => {
            stroke = Some(StrokeSpec {
                color: *color,
                alpha: 1.0,
                width: run_scale,
                dash: None,
                cap: LineCap::Butt,
                join: LineJoin::Miter,
                miter_limit: 4.0,
            });
        }
        Some(
            solid @ Stroke::Solid {
                color,
                width,
                dash,
                cap,
                join,
                ..
            },
        ) => {
            let width_user = match width {
                Width::OnePixel | Width::OneLegacy => Some(1.0),
                Width::Scaled(value) => Some(*value),
                Width::Count(value) => Some(*value as f64),
                Width::Zero => None,
            };
            if let Some(width_user) = width_user {
                if width_user.is_finite() && width_user > 0.0 {
                    let dash = dash
                        .as_ref()
                        .map(|Dash(values)| values.iter().map(|v| v * run_scale).collect());
                    let (line_join, miter_limit) = match join {
                        None => (LineJoin::Miter, 4.0),
                        Some(ModelLineJoin::Round) => (LineJoin::Round, 4.0),
                        Some(ModelLineJoin::Bevel) => (LineJoin::Bevel, 4.0),
                        Some(ModelLineJoin::Miter { limit }) => {
                            if limit.is_finite() && *limit >= 1.0 {
                                (LineJoin::Miter, *limit as f32)
                            } else {
                                losses.push(
                                    "stroke-join",
                                    format!("miter limit {limit} is not usable; default 4 used"),
                                );
                                (LineJoin::Miter, 4.0)
                            }
                        }
                    };
                    let line_cap = match cap {
                        None | Some(ModelLineCap::Butt) => LineCap::Butt,
                        Some(ModelLineCap::Round) => LineCap::Round,
                        Some(ModelLineCap::Square) => LineCap::Square,
                    };
                    stroke = Some(StrokeSpec {
                        color: *color,
                        alpha: clamp_alpha(stroke_opacity(solid)),
                        width: width_user * run_scale,
                        dash,
                        cap: line_cap,
                        join: line_join,
                        miter_limit,
                    });
                }
            }
        }
    }
    (fill_spec, stroke)
}

/// GDI pen-style dash patterns (the reference renderer's lengths per pen
/// style, in user units before the pen's stored scale).
const GDI_DASH_PATTERNS: [&[f64]; 5] = [
    &[],
    &[5.0, 5.0],
    &[1.0, 1.0],
    &[5.0, 5.0, 1.0, 5.0],
    &[5.0, 5.0, 1.0, 1.0, 1.0, 5.0],
];

/// Resolves paint from the resolved [`DevicePaint`] vocabulary (the SVG
/// ingest's carrier): the pen's style bitmask encodes the dash family, the
/// geometric bit, the end cap, and the line join.
fn resolve_device_paint(
    paint: &DevicePaint,
    fill_enabled: bool,
    run_scale: f64,
    canvas_scale: f64,
    losses: &mut LossReport,
) -> (Option<FillSpec>, Option<StrokeSpec>) {
    let mut fill_spec = None;
    if fill_enabled {
        match &paint.brush {
            None => {}
            Some(DeviceBrush::Solid { style, color }) => match *style {
                0 => {
                    fill_spec = Some(FillSpec::Solid {
                        color: *color,
                        alpha: 1.0,
                    });
                }
                1 => {}
                other => losses.push(
                    "brush-style",
                    format!("brush style {other} is not rasterized"),
                ),
            },
            Some(DeviceBrush::Pattern { id }) => {
                fill_spec = Some(FillSpec::RasterPattern {
                    id: id.clone(),
                    alpha: 1.0,
                });
            }
        }
    }

    let Some(pen) = &paint.pen else {
        return (fill_spec, None);
    };
    let base_style = pen.style & 0x0F;
    if base_style == 5 {
        // PS_NULL
        return (fill_spec, None);
    }
    if base_style == 6 || base_style == 7 {
        losses.push(
            "pen-style",
            format!("pen style {base_style} is not representable; solid used"),
        );
    }
    let geometric = pen.style & 0x0001_0000 != 0;
    let (width_user, dash_scale) = if geometric {
        (
            pen.width.x as f64 / canvas_scale,
            pen.width.x as f64 / canvas_scale,
        )
    } else {
        // A cosmetic pen is a literal one-pixel (one drawing user unit)
        // pen; the canonical cosmetic dash carries its stored scale in the
        // width slot.
        let stored = pen.width.x as f64;
        (1.0, if stored > 0.0 { stored } else { 1.0 })
    };
    if !width_user.is_finite() || width_user <= 0.0 {
        return (fill_spec, None);
    }
    let cap = match pen.style & 0x0300 {
        0x0200 => LineCap::Butt,
        0x0100 => LineCap::Square,
        _ => LineCap::Round,
    };
    let join = match pen.style & 0x3000 {
        0x1000 => LineJoin::Bevel,
        0x2000 => LineJoin::Miter,
        _ => LineJoin::Round,
    };
    let dash = match GDI_DASH_PATTERNS.get(base_style as usize) {
        Some(pattern) if !pattern.is_empty() => Some(
            pattern
                .iter()
                .map(|length| length * dash_scale * run_scale)
                .collect(),
        ),
        _ => None,
    };
    let miter_limit = paint
        .miter_limit
        .filter(|limit| limit.is_finite() && *limit >= 1.0 && *limit <= 1000.0)
        .unwrap_or(10.0);
    (
        fill_spec,
        Some(StrokeSpec {
            color: pen.color,
            alpha: 1.0,
            width: width_user * run_scale,
            dash,
            cap,
            join,
            miter_limit,
        }),
    )
}

/// The fill's opacity: the `Fill::opacity` field with the `gradients`
/// feature, fully opaque without it.
#[cfg(feature = "gradients")]
fn fill_opacity(fill: &Fill) -> f32 {
    fill.opacity
}

#[cfg(not(feature = "gradients"))]
fn fill_opacity(_fill: &Fill) -> f32 {
    1.0
}

/// The stroke's opacity: `Stroke::Solid::opacity` with the `gradients`
/// feature, fully opaque without it.
#[cfg(feature = "gradients")]
fn stroke_opacity(stroke: &Stroke) -> f32 {
    match stroke {
        Stroke::Solid { opacity, .. } => *opacity,
        _ => 1.0,
    }
}

#[cfg(not(feature = "gradients"))]
fn stroke_opacity(_stroke: &Stroke) -> f32 {
    1.0
}

/// Clamps an alpha/opacity value into `0..=1`.
fn clamp_alpha(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Quantizes an alpha in `0..=1` to the 8-bit channel.
pub(super) fn alpha_byte(alpha: f32) -> u8 {
    (clamp_alpha(alpha) * 255.0).round() as u8
}

/// Builds the tiny-skia stroke from a resolved stroke spec.
fn build_stroke(spec: &StrokeSpec, losses: &mut LossReport) -> Option<SkStroke> {
    if !spec.width.is_finite() || spec.width <= 0.0 {
        return None;
    }
    let stroke_dash = spec
        .dash
        .as_ref()
        .and_then(|values| build_dash(values, losses));
    Some(SkStroke {
        width: spec.width as f32,
        miter_limit: spec.miter_limit,
        line_cap: spec.cap,
        line_join: spec.join,
        dash: stroke_dash,
    })
}

fn build_dash(values: &[f64], losses: &mut LossReport) -> Option<StrokeDash> {
    if values.is_empty() {
        return None;
    }
    let mut array: Vec<f32> = Vec::with_capacity(values.len());
    for value in values {
        if !value.is_finite() || *value < 0.0 {
            losses.push(
                "stroke-dash",
                format!("dash entry {value} is not usable; dash array ignored"),
            );
            return None;
        }
        array.push(*value as f32);
    }
    if array.len() % 2 == 1 {
        let duplicate = array.clone();
        array.extend(duplicate);
    }
    match StrokeDash::new(array, 0.0) {
        Some(dash) => Some(dash),
        None => {
            losses.push(
                "stroke-dash",
                "dash array is degenerate; dash array ignored",
            );
            None
        }
    }
}

/// Parses a bare provenance rectangle: numeric geometry plus a hex fill.
fn bare_rect(rect: &BareRect) -> Option<(Path, Color)> {
    let x: f64 = rect.x.trim().parse().ok()?;
    let y: f64 = rect.y.trim().parse().ok()?;
    let width: f64 = rect.width.trim().parse().ok()?;
    let height: f64 = rect.height.trim().parse().ok()?;
    if ![x, y, width, height].iter().all(|value| value.is_finite()) {
        return None;
    }
    let (left, right) = if width < 0.0 {
        (x + width, x)
    } else {
        (x, x + width)
    };
    let (top, bottom) = if height < 0.0 {
        (y + height, y)
    } else {
        (y, y + height)
    };
    let path = geometry::rect_path_f64(left, top, right, bottom)?;
    let color = parse_hex_color(&rect.fill)?;
    Some((path, color))
}

fn parse_hex_color(text: &str) -> Option<Color> {
    let hex = text.trim().strip_prefix('#')?;
    let nibble = |byte: u8| -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    };
    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => {
            let r = nibble(bytes[0])? * 17;
            let g = nibble(bytes[1])? * 17;
            let b = nibble(bytes[2])? * 17;
            Some(Color::new(r, g, b))
        }
        6 => {
            let r = (nibble(bytes[0])? << 4) | nibble(bytes[1])?;
            let g = (nibble(bytes[2])? << 4) | nibble(bytes[3])?;
            let b = (nibble(bytes[4])? << 4) | nibble(bytes[5])?;
            Some(Color::new(r, g, b))
        }
        _ => None,
    }
}
