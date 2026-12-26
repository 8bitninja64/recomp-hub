//! Whether a game can be played right now, decided only from facts on disk: the program exists,
//! every input the player chose still exists unchanged, and the preparation result is present.
//! Recomp Hub never shows "Ready to play" from remembered state alone.

use crate::context::GameContext;
use crate::launch::{find_program, LaunchError};
use crate::state::{stamp, GameState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Ready,
    /// Setup must run (first start, or something it produced is gone).
    SetupRequired(String),
    /// The installation itself is broken (the program is missing, outside the folder...).
    Problem(String),
}

impl Status {
    pub fn is_ready(&self) -> bool {
        matches!(self, Status::Ready)
    }
}

pub fn check(ctx: &GameContext, state: &GameState) -> Status {
    let Some(program) = ctx.manifest.launch_program() else {
        return Status::Problem("This game has no version for this operating system.".into());
    };
    match find_program(ctx, program) {
        Ok(_) => {}
        Err(e @ (LaunchError::ProgramMissing(_) | LaunchError::OutsideGameFolder(_) | LaunchError::NotExecutable(_))) => {
            return Status::Problem(e.to_string());
        }
        Err(e) => return Status::Problem(e.to_string()),
    }
    for input in &ctx.manifest.inputs {
        let Some(chosen) = state.inputs.get(&input.id) else {
            return Status::SetupRequired(format!("Setup needs: {}.", input.label));
        };
        match stamp(&chosen.path) {
            None => {
                return Status::SetupRequired(format!(
                    "Your game files were not found at {}. Choose them again.",
                    chosen.path.display()
                ));
            }
            Some((size, modified)) if (size, modified) != (chosen.size, chosen.modified) => {
                return Status::SetupRequired("Your game files changed since setup. Check them again.".into());
            }
            Some(_) => {}
        }
    }
    if !crate::prepare::is_prepared(ctx, state) {
        return Status::SetupRequired("The game has to be prepared once before playing.".into());
    }
    Status::Ready
}
