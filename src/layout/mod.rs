//! Text layout: line-break opportunities, bidirectional ordering, line breaking,
//! smart quotes, and a multi-run paragraph API.
//!
//! The module is font-independent and works on plain text and byte offsets; the
//! raster lane ([`crate::raster`]) shapes and measures glyphs. When both the
//! `layout` and `raster` features are enabled, rasterized text runs use this
//! module for bidirectional ordering and line breaks.
//!
//! * [`segment`] — line-break opportunities: UAX #14, JLREQ/CLREQ kinsoku
//!   ([`segment::Kinsoku`]), Korean word rules, Indic akshara breaks, mandatory
//!   breaks, and grapheme-cluster emergency breaks.
//! * [`bidi`] — Unicode Bidirectional Algorithm (UAX #9): embedding levels,
//!   line reordering and mirroring.
//! * [`linebreak`] — line breaking on Knuth and Plass's box/glue/penalty model.
//! * [`quotes`] — smart quotes: straight quotes become a language's quotation
//!   marks.
//! * [`paragraph`] — multi-run paragraph layout: styled runs in, positioned
//!   runs on lines out.
//!
//! Adapted from Photocraft's `craft-text` crate (MIT OR Apache-2.0); see the
//! repository `NOTICE`.

pub mod bidi;
pub mod linebreak;
pub mod paragraph;
pub mod quotes;
pub mod segment;
