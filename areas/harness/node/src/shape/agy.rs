//! What Antigravity reads. Not written yet: [`HARNESSES`] says so, and the
//! node answers that instead of calling [`read`].
//!
//! [`HARNESSES`]: ahjo_harness_contract::shape::HARNESSES

use super::Roots;
use ahjo_harness_contract::shape::Shape;
use std::path::Path;

pub fn read(_: &Roots, _: &Path) -> Shape {
    Shape::default()
}
