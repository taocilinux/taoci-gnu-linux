//! How everything in Glaze moves. `glaze-compositor` and the motion preview
//! both use this crate, so what was tuned in the preview is what the desktop
//! does.

pub mod bar;
pub mod body;
pub mod jelly;
pub mod knob;
pub mod morph;
pub mod motion;
pub mod shaders;
pub mod shape;

pub use sysanim;
