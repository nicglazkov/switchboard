//! What the renderer asks of a scene: its shapes, where they are now, and the light and water around them.

use crate::camera::Shot;
use crate::harbor::Mark;
use crate::math::V3;
use crate::model::Drawn;
use crate::season::Look;
use crate::shapes::Mesh;
use crate::state::Spot;

/// The most the water can take in.
pub const ISLES: usize = 12;
pub const POSTS: usize = 12;
pub const LAMPS: usize = 24;

/// A building that the water mirrors: where it stands, how tall it is, half its width and its color.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Post {
    pub at: [f32; 2],
    pub tall: f32,
    pub half: f32,
    pub color: [f32; 3],
}

/// The beam that falls on things: where it comes from, which way it goes and how strong it is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ray {
    pub from: V3,
    pub to: V3,
    pub power: f32,
}

/// Everything around the parts.
#[derive(Debug, Clone, PartialEq)]
pub struct Air {
    pub look: Look,
    /// How far into the sway it is, 0 to 1.
    pub turn: f32,
    /// How far everything but the water has moved sideways.
    pub pan: f32,
    /// How far ice may reach from a shore. Nothing that sails comes closer than that.
    pub ice: f32,
    /// x, z, radius, how flat.
    pub isles: Vec<[f32; 4]>,
    pub posts: Vec<Post>,
    /// Lamps that leave a streak on the water: x, y, z, how bright.
    pub lamps: Vec<[f32; 4]>,
    pub ray: Ray,
    pub optics: Optics,
}

/// What depends on how far away the scene is looked at from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Optics {
    /// How far behind what the camera looks at the water starts to fade into the sky, and where it's gone.
    pub haze: [f32; 2],
    /// How far the eye moves for the soft background, as a part of its distance.
    pub lens: f32,
    /// How much around the middle gets shadows, and how soft the sun's are.
    pub reach: f32,
    pub soft: f32,
    /// The edge of the beam and its middle, as cosines.
    pub cone: [f32; 2],
    /// How softly that edge starts: 1 is plain, more is softer.
    pub edge: f32,
    /// The most light the beam can send off anything. Water mirrors the lamp far brighter than a screen can show.
    pub dazzle: f32,
}

pub trait Scene {
    fn meshes(&self) -> &[Mesh];
    fn drawn(&self) -> Vec<Drawn>;
    fn air(&self) -> Air;
    /// The things the app may write a name at, and where they are.
    fn names(&self) -> Vec<(Spot, V3)> {
        vec![]
    }
    /// What can be pointed at in the live harbor, as this shot of it shows it.
    fn marks(&self, _: &Shot) -> Vec<Mark> {
        vec![]
    }
}
