//! Meshes, what they're made of, and the tree of parts that carries them.

use crate::math::{M4, V3, hex, v3};
use crate::shapes::Mesh;

/// How a part is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Solid,
    /// Made of what its corners say (`parts::Stuff`). Snow lies on it.
    Stuff,
    /// See-through, over what is behind it.
    Glass,
    /// Light in the air: added to what is behind it, fading along the part's own X.
    Beam,
    /// The bloom around a lamp. Always turned to the camera.
    Halo,
    /// The sea.
    Water,
    /// A flag, still flat: x and y on the cloth, how far off it something is sewn on, and for a normal the root of its
    /// color. Its paint's color is how open it is, how fast it's moving and which flag it is, and `glow` how much it's lit.
    Cloth,
    /// Light that a lamp throws on the ground.
    Pool,
    /// Falling snow. Its shape is all the flakes, and the renderer moves them.
    Flake,
    /// The foam behind a ship. Its shape is a flat plate.
    Wake,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    pub color: [f32; 3],
    pub alpha: f32,
    pub rough: f32,
    /// A clear coat on top: how much, and how rough.
    pub coat: f32,
    pub coat_rough: f32,
    pub metal: f32,
    pub glow: [f32; 3],
    pub kind: Kind,
}

impl Paint {
    pub fn new(color: u32, rough: f32, coat: f32, coat_rough: f32) -> Paint {
        Paint { color: hex(color), alpha: 1., rough, coat, coat_rough, metal: 0., glow: [0.; 3], kind: Kind::Solid }
    }

    pub fn kind(self, kind: Kind, alpha: f32) -> Paint {
        Paint { kind, alpha, ..self }
    }
}

pub type Node = usize;

#[derive(Debug, Clone)]
struct Joint {
    parent: Node,
    at: M4,
    shown: bool,
}

#[derive(Debug, Clone)]
pub struct Part {
    pub mesh: usize,
    pub paint: usize,
    pub node: Node,
    /// Whether it makes a shadow.
    pub casts: bool,
}

/// One part, ready to draw.
#[derive(Debug, Clone, Copy)]
pub struct Drawn {
    pub mesh: usize,
    pub at: M4,
    pub paint: Paint,
    pub casts: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Model {
    pub meshes: Vec<Mesh>,
    pub paints: Vec<Paint>,
    joints: Vec<Joint>,
    parts: Vec<Part>,
}

impl Model {
    pub fn new() -> Model {
        Model { joints: vec![Joint { parent: 0, at: M4::ONE, shown: true }], ..Default::default() }
    }

    /// Takes all parts away, but keeps the shapes.
    pub fn clear(&mut self) {
        *self = Model { meshes: std::mem::take(&mut self.meshes), ..Model::new() };
    }

    pub fn mesh(&mut self, m: Mesh) -> usize {
        self.meshes.push(m);
        self.meshes.len() - 1
    }

    pub fn paint(&mut self, p: Paint) -> usize {
        self.paints.push(p);
        self.paints.len() - 1
    }

    /// A joint under `parent`; 0 is the world.
    pub fn joint(&mut self, parent: Node, at: M4) -> Node {
        self.joints.push(Joint { parent, at, shown: true });
        self.joints.len() - 1
    }

    pub fn put(&mut self, parent: Node, mesh: usize, paint: usize, at: V3) -> Node {
        let node = self.joint(parent, M4::move_to(at));
        self.parts.push(Part { mesh, paint, node, casts: true });
        node
    }

    /// Like `put`, for something that makes no shadow.
    pub fn put_light(&mut self, parent: Node, mesh: usize, paint: usize, at: V3) -> Node {
        let node = self.put(parent, mesh, paint, at);
        if let Some(p) = self.parts.last_mut() {
            p.casts = false;
        }
        node
    }

    pub fn set(&mut self, node: Node, at: M4) {
        self.joints[node].at = at;
    }

    pub fn show(&mut self, node: Node, on: bool) {
        self.joints[node].shown = on;
    }

    /// Where a joint's middle is in the world.
    #[cfg(test)]
    pub fn place(&self, mut node: Node) -> V3 {
        let mut p = V3::ZERO;
        while node != 0 {
            p = self.joints[node].at.point(p);
            node = self.joints[node].parent;
        }
        p
    }

    /// Every part that shows, with its place in the world.
    pub fn drawn(&self) -> Vec<Drawn> {
        let mut world: Vec<Option<M4>> = Vec::with_capacity(self.joints.len());
        for (i, j) in self.joints.iter().enumerate() {
            // A parent is always made before its children.
            let up = if i == 0 { Some(M4::ONE) } else { world[j.parent] };
            world.push(up.filter(|_| j.shown).map(|m| m * j.at));
        }
        self.parts
            .iter()
            .filter_map(|p| {
                let paint = self.paints[p.paint];
                let lit = matches!(paint.kind, Kind::Beam | Kind::Halo | Kind::Pool);
                (!lit || paint.alpha > 0.002).then_some(())?;
                Some(Drawn { mesh: p.mesh, at: world[p.node]?, paint, casts: p.casts })
            })
            .collect()
    }
}

/// Move, turn, then scale: the usual order for a joint.
pub fn stand(p: V3, turn: M4, s: f32) -> M4 {
    M4::move_to(p) * turn * M4::scale(v3(s, s, s))
}
