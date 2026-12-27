pub mod cli;
pub mod conflict;
pub mod ignore;
pub mod stow;
pub mod symlink;

use std::path::PathBuf;
use std::slice;

use thiserror::Error;

use conflict::ConflictSet;
use ignore::Patterns;
use stow::{StowPlan, execute_actions, plan_stow, plan_unstow};

/// The operation to perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Stow,
    Unstow,
    Restow,
}

/// Configuration for a stow run.
#[derive(Debug)]
pub struct Config {
    pub stow_dir: PathBuf,
    pub target_dir: PathBuf,
    pub operation: Operation,
    pub dry_run: bool,
    pub adopt: bool,
    pub verbose: u8,
}

#[derive(Debug, Error)]
pub enum StowError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("package not found: {0}")]
    PackageNotFound(String),

    #[error(
        "invalid package name: '{0}' (must be a directory inside the stow directory, without '..')"
    )]
    InvalidPackageName(String),

    #[error("invalid regex pattern: {0}")]
    InvalidPattern(#[from] regex::Error),

    #[error("conflicts detected:\n{0}")]
    Conflicts(ConflictSet),
}

/// Run the stow operation for the given packages.
pub fn run(config: &Config, packages: &[String], patterns: &Patterns) -> Result<(), StowError> {
    let (unstow, stow) = match config.operation {
        Operation::Stow => (&[][..], packages),
        Operation::Unstow => (packages, &[][..]),
        Operation::Restow => (packages, packages),
    };
    if config.dry_run || stow.is_empty() {
        return run_plan(config, unstow, stow, patterns);
    }

    // Find conflicts before changing anything, as they would leave only some of
    // the packages stowed.
    let (_, conflicts) = make_plan(config, unstow, stow, patterns)?;
    if !conflicts.is_empty() {
        return Err(StowError::Conflicts(conflicts));
    }
    run_plan(config, unstow, &[], patterns)?;
    stow_in_turn(config, stow, patterns)
}

/// Stow the packages one at a time, so that each package's planning sees the
/// real filesystem state updated by the previous package's execution. A plan for
/// all of them compares paths exactly, so where the filesystem ignores case, it
/// takes `Bin` in one package and `bin` in another for two paths.
fn stow_in_turn(
    config: &Config,
    packages: &[String],
    patterns: &Patterns,
) -> Result<(), StowError> {
    packages
        .iter()
        .try_for_each(|pkg| run_plan(config, &[], slice::from_ref(pkg), patterns))
}

/// Plan unstowing the packages in `unstow`, then stowing those in `stow`.
fn make_plan(
    config: &Config,
    unstow: &[String],
    stow: &[String],
    patterns: &Patterns,
) -> Result<(StowPlan, ConflictSet), StowError> {
    let mut plan = StowPlan::default();
    let mut conflicts = ConflictSet::default();
    plan_unstow(unstow, config, patterns, &mut plan)?;
    for pkg in stow {
        plan_stow(pkg, config, patterns, &mut conflicts, &mut plan)?;
    }
    Ok((plan, conflicts))
}

/// Make a plan and execute it, or print it in a dry run. A conflict leaves the
/// target as it was.
fn run_plan(
    config: &Config,
    unstow: &[String],
    stow: &[String],
    patterns: &Patterns,
) -> Result<(), StowError> {
    let (plan, conflicts) = make_plan(config, unstow, stow, patterns)?;

    if config.verbose >= 2 {
        for a in &plan.actions {
            eprintln!("[bestow] planned: {a}");
        }
    }
    if !conflicts.is_empty() {
        return Err(StowError::Conflicts(conflicts));
    }
    if config.dry_run {
        for a in &plan.actions {
            println!("[dry-run] {a}");
        }
        return Ok(());
    }
    execute_actions(&plan.actions, config, patterns)
}
