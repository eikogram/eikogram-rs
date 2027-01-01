//! Integration tests for the geometry/path-operations module, adapted from
//! craft-pathops's `tests/it` suite (ops, regressions, origins, hostile
//! parameters, pinned Pathfinder output, straight cuts).
#![cfg(feature = "pathops")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "pathops/common/mod.rs"]
mod common;
#[path = "pathops/hostile_params.rs"]
mod hostile_params;
#[path = "pathops/ops.rs"]
mod ops;
#[path = "pathops/origins.rs"]
mod origins;
#[path = "pathops/pathfinder_pinned.rs"]
mod pathfinder_pinned;
#[path = "pathops/regressions.rs"]
mod regressions;
#[path = "pathops/straight_cuts.rs"]
mod straight_cuts;
