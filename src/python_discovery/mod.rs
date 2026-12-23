//! Python test discovery module.
//!
//! This module provides functionality for discovering tests in Python code
//! by parsing the AST and identifying test functions and classes based on
//! configurable naming patterns.

mod cases;
mod constant_resolver;
mod discovery;
mod module_resolver;
pub mod pattern;
mod semantic_analyzer;

// Re-export public API
pub use cases::{format_cannot_expand_warning, CannotExpandReason, CasesExpansion};
pub use discovery::{discover_tests_with_inheritance, TestDiscoveryConfig, TestInfo};
pub(crate) use discovery::{DiscoveredModule, DiscoveryCache};
