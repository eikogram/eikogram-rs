// Adapted from craft-pathops `src/lib.rs` (crate root) (craft-libs, MIT OR Apache-2.0); see NOTICE.
//! Geometry and path operations, adapted from Photocraft's `craft-geom` and
//! `craft-pathops` (craft-libs, MIT OR Apache-2.0).
//!
//! This module is the eikogram home of the anchor-based editable path model
//! ([`geom::PathData`]) and the curve-preserving path operations built on it:
//! booleans over `linesweeper` ([`boolean`], [`unite_all`], [`normalize`]),
//! Pathfinder and Shape Builder regions ([`pathfinder`], [`regions`],
//! [`merge_regions`]), Live Paint ([`live_paint`], [`adjacency`]), offset
//! path and outline stroke ([`offset_path`], [`outline_stroke`]), simplify
//! and the other editing operators ([`simplify`], [`simplify_with`]), cubic
//! fitting ([`fit_cubics`]), shape recognition, live corners and arc-length
//! parameterisation.
//!
//! [`PathData`] converts to and from eikogram's format-neutral
//! [`PathGeometry`](crate::PathGeometry) segment list through the adapters
//! in [`adapt`].
//!
//! Coordinates are document points (1/72 in), y pointing down.
//!
//! Upstream provenance: the `geom` subtree is adapted from `craft-geom` and
//! the rest from `craft-pathops`, both in craft-libs
//! (https://github.com/storytold/craft-libs, `crates/geom` and
//! `crates/pathops`), Copyright (c) 2026 ArtCraft Team and the craft-libs
//! contributors, licensed under MIT OR Apache-2.0. Booleans use the vendored
//! patched `linesweeper` 0.5.0 fork (`vendor/linesweeper`, MIT OR Apache-2.0).
//! See `NOTICE`.

// The upstream sources use Rust 2024 let chains (`if a && let Some(b) = c`).
// In this edition-2021 crate they are written as nested conditions, which
// clippy would otherwise ask to collapse back into let chains.
#![allow(clippy::collapsible_if)]

pub mod adapt;
pub mod addons;
mod boolean;
mod budget;
mod edit;
mod fit;
pub mod geom;
mod halves;
mod offset;
mod pathfinder;
mod planar;
mod scanline;
mod straight;
mod sweep_axis;
mod thickness;
mod trap;
mod weld;

pub use adapt::{path_data_to_path_geometry, path_geometry_to_path_data};

pub use geom::arc::ArcPath;
pub use geom::path::{Anchor, AnchorKind, FillRule, PathData, SubPath};
pub use geom::{BezPath, Point, Rect};

pub use boolean::{
    area, boolean, boolean_n, normalize, try_area, try_boolean, try_boolean_checked, try_boolean_n,
    try_normalize, try_normalize_in_parts, try_unite_all, try_unite_all_with, unite_all,
    unite_all_with, BoolOp, DEFAULT_PRECISION,
};
pub use edit::{
    add_anchor_points, auto_simplify_level, average, join, refitted_key_anchor,
    refitted_key_anchor_where, remove_anchor, remove_anchors, remove_redundant_points, simplify,
    simplify_level_tolerance, simplify_part, simplify_with, simplify_with_origin, smooth,
    smooth_level, smooth_level_with_origin, smooth_options, smooth_part, split_into_grid,
    start_nearest, start_nearest_with_anchors, AverageAxis, SimplifiedPart, SimplifyOptions,
    MAX_GRID_CELLS, SIMPLIFY_LEVEL, SMOOTH_AUTO_LEVEL, START_SNAP,
};
pub use fit::{fit_cubics, fit_cubics_through};
pub use offset::{
    offset_path, outline_stroke, stroke_region, try_offset_path, try_stroke_region, Cap, Join,
    MAX_OFFSET_SEGMENT_PAIRS,
};
pub use pathfinder::{
    merge_regions, pathfinder, pathfinder_with, pathfinder_woven, region_at, regions, regions_with,
    regions_within, regions_woven, try_pathfinder_with, try_pathfinder_woven, try_regions_woven,
    FaceMerger, FilledSweep, PathfinderOp, Raised, Region, Shape, Weave, WovenSplit,
};
pub use planar::{
    adjacency, cut_out, encloses_area, find_gaps, find_gaps_with_report, has_open_path,
    interior_point, live_paint, live_paint_with_gaps, run_around, shape_builder,
    shape_builder_with_gap, shape_builder_with_gap_report, shape_builder_with_mixed_lines,
    shape_builder_with_sweep, try_find_gaps, try_live_paint, try_live_paint_with_gaps,
    try_shape_builder_with_gap_report, try_shape_builder_with_mixed_lines,
    try_shape_builder_with_sweep, Adjacency, BuilderArrangement, GapSearchReport, MapEdge, MapFace,
    MapOutline, TooManyPieces, SHAPE_BUILDER_MAX_GAP, SHAPE_BUILDER_MAX_MAP_EDGES,
    SHAPE_BUILDER_MAX_SEGMENTS,
};
pub use thickness::{
    thinner_than, thinner_than_within, ThicknessBudget, MAX_DOCUMENT_THICKNESS_WORK,
    MAX_THICKNESS_PIECES,
};
pub use trap::{trap_band, try_trap_band, TRAP_HEIGHT_WIDTH_RANGE, TRAP_MAX_WIDTH, TRAP_MIN_WIDTH};

/// Errors from fallible operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PathOpsError {
    #[error("input contains NaN or infinite coordinates")]
    NonFinite,
    #[error("input path could not be closed")]
    OpenPath,
    #[error("the shapes are too degenerate to combine")]
    Degenerate,
    #[error("the shapes cross themselves and each other too often to combine")]
    TooComplex,
}
