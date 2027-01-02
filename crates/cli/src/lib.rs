//! Project generator (`relega new`) and environment diagnostics (`relega doctor`) library
//! powering the standalone `relega` binary.

pub mod doctor;
pub mod templates;

use std::io;

use thiserror::Error;

/// Errors returned by `relega` CLI scaffolding and diagnostic operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CliError {
    /// Invalid project or crate name supplied to `relega new`.
    #[error(
        "invalid project name `{0}`: use ASCII letters, digits, `-`, or `_` starting with a letter"
    )]
    InvalidProjectName(String),
    /// Target directory already exists and `--force` was not passed.
    #[error("target directory `{0}` already exists (pass `--force` to overwrite)")]
    TargetExists(String),
    /// Requested template/storage/flag combination is unsupported; rejected before creating files.
    #[error("unsupported starter combination ({template:?} + {storage:?}): {reason}")]
    UnsupportedCombination {
        /// Selected starter template.
        template: TemplateKind,
        /// Selected storage backend.
        storage: StorageBackend,
        /// Actionable explanation shown before writing any files.
        reason: String,
    },
    /// Underlying filesystem I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

pub use doctor::{CheckStatus, DoctorCheck, DoctorReport, run_doctor};
pub use templates::{
    DeployKit, GeneratedProject, OverwritePolicy, ProjectOptions, STARTER_MATRIX,
    StarterMatrixEntry, StarterSupport, StorageBackend, TemplateKind, generate_project,
    starter_entry, starter_matrix, validate_project_name, validate_project_options,
};
