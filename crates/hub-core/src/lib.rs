//! Recomp Hub's services, independent of the user interface: everything here is usable (and
//! tested) without a window.

pub mod context;
pub mod ini;
pub mod install;
pub mod instance;
pub mod launch;
pub mod net;
pub mod online;
pub mod options;
pub mod prepare;
pub mod safe_mode;
pub mod shaders;
pub mod state;
pub mod status;
pub mod system;
pub mod theme;
pub mod verify;

pub use context::{GameContext, SystemDirs};
pub use instance::{InstanceError, InstanceLock};
pub use state::{GameState, HubSettings, SetupStep, UpdateState, WhilePlaying};
pub use status::Status;
pub use system::{system_accessibility, Accessibility};
