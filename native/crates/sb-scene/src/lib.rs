//! The picture beside setup: a small harbor with a lighthouse for each computer, a sailboat for each phone, a house for
//! each account, a signal flag for each optional setting and a ship for the first chat.
//!
//! The app says what's true (`Setup`) and where there's room (`View`). A thread of its own draws the scene offscreen
//! and hands back finished pictures, and only while something moves. When there's no graphics chip, when drawing fails
//! or is too slow, the app shows `still` instead.

#[cfg(feature = "gpu")]
pub mod camera;
#[cfg(feature = "gpu")]
mod flags;
#[cfg(feature = "gpu")]
pub mod gpu;
#[cfg(feature = "gpu")]
mod hand;
pub mod harbor;
#[cfg(feature = "gpu")]
pub mod islands;
#[cfg(feature = "gpu")]
pub mod live;
#[cfg(feature = "gpu")]
pub mod look;
#[cfg(feature = "gpu")]
pub mod math;
#[cfg(feature = "gpu")]
mod model;
#[cfg(feature = "gpu")]
mod parts;
#[cfg(feature = "gpu")]
mod routes;
#[cfg(feature = "gpu")]
pub mod scene;
#[cfg(feature = "gpu")]
pub mod season;
#[cfg(feature = "gpu")]
mod shapes;
#[cfg(feature = "gpu")]
mod signs;
#[cfg(feature = "gpu")]
mod spring;
#[cfg(feature = "gpu")]
pub mod stage;
mod state;
mod stills;
#[cfg(feature = "gpu")]
mod traffic;

#[cfg(feature = "gpu")]
pub use gpu::find_chip;
#[cfg(feature = "gpu")]
pub use stage::{Frame, News, Stage, Why, wait_closed};
pub use state::{Account, Device, Flag, Kind, Link, Names, Setup, Sign, Spot, Step, View};
pub use stills::{BACK, INSTALLER, SIZE, Still, all_stills, installer_still, same_flags, still};
