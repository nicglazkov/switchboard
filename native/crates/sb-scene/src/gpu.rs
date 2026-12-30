//! Draws the scene on the graphics chip into memory, with wgpu: Vulkan on Linux, Metal on a Mac, DirectX 12 on
//! Windows. Nothing here opens a window or touches GPUI. Everything it holds is given back when it's dropped.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use bytemuck::{Pod, Zeroable};

use crate::camera::Camera;
use crate::harbor::Map;
use crate::look;
use crate::math::{M4, V3, v3};
use crate::model::{Drawn, Kind};
use crate::parts::{STUFF, Stuff, stuff};
use crate::scene::{Air, ISLES, LAMPS, Optics, POSTS, Scene};
use crate::stage::{Draw, Frame, Pass, SOFT, Why};
use crate::state::{Names, View};

const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const OUT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Samples for each pixel while something moves.
const EDGES: u32 = 4;
/// The most pixels across a picture, whatever the screen.
const WIDEST: f32 = 2560.;
/// How sharp the moving picture is at most. The settled one goes to 2.
const MOVING: f32 = 1.25;
const LEAST: f32 = 0.55;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct World {
    proj_view: [[f32; 4]; 4],
    sun_view: [[f32; 4]; 4],
    sky_view: [[f32; 4]; 4],
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    sky_dir: [f32; 4],
    sky_color: [f32; 4],
    rays: [f32; 4],
    around: [[f32; 4]; 9],
    top: [f32; 4],
    low: [f32; 4],
    horizon: [f32; 4],
    glow: [f32; 4],
    deep: [f32; 4],
    mid: [f32; 4],
    pale: [f32; 4],
    foam: [f32; 4],
    ray_at: [f32; 4],
    ray_to: [f32; 4],
    sea: [f32; 4],
    isles: [[f32; 4]; ISLES],
    posts: [[f32; 4]; POSTS],
    paints: [[f32; 4]; POSTS],
    lamps: [[f32; 4]; LAMPS],
    stuff: [[f32; 4]; STUFF],
    skins: [[f32; 4]; STUFF],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Show {
    mid: [f32; 2],
    mixed: f32,
    exposure: f32,
    vignette: f32,
    pad: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vert {
    pos: [f32; 3],
    /// Which way it faces, and what it's made of.
    nor: [i8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Inst {
    rows: [[f32; 4]; 3],
    color: [f32; 4],
    skin: [f32; 4],
    glow: [f32; 4],
}

/// Which parts are drawn together, in this order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Casts,
    Solid,
    Glass,
    Light,
}

struct Run {
    key: Key,
    many: Range<u32>,
}

/// What's drawn together: the same shape, in the same passes.
type Key = (Class, usize, Seen);

/// Which of the pictures a part can be seen in: the camera's, and those of the two lights.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Seen([bool; 3]);

/// A picture to draw into, with its depth.
struct Target {
    view: wgpu::TextureView,
    many: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    size: [u32; 2],
}

/// A finished picture and the memory it's copied to.
struct Out {
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    buf: wgpu::Buffer,
    size: [u32; 2],
    row: u32,
}

/// A picture on its way back, in `Gpu::outs[slot]`.
struct Sent {
    slot: usize,
    told: (Names, Map),
    index: wgpu::SubmissionIndex,
    ok: Arc<AtomicBool>,
}

struct Pipes {
    /// For the moving picture and then for the soft samples, like the parts.
    sky: [wgpu::RenderPipeline; 2],
    shadow: wgpu::RenderPipeline,
    /// Solid, glass and light, for the moving picture and then for the soft samples.
    parts: [[wgpu::RenderPipeline; 3]; 2],
    stack: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
}

struct Lamp {
    view: wgpu::TextureView,
    buf: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    broken: Arc<AtomicBool>,
    pub name: String,
    /// How long it took to find the chip, to open it, and to compile the shaders, from the start.
    pub took: [std::time::Duration; 3],
    /// Of the last picture: waiting for the chip, and copying it out.
    pub spent: [std::time::Duration; 2],
    pipes: Pipes,
    verts: wgpu::Buffer,
    index: wgpu::Buffer,
    /// Where each mesh is in those two: its indices and its first corner.
    meshes: Vec<(Range<u32>, i32)>,
    /// The middle of each and how far it reaches.
    balls: Vec<(V3, f32)>,
    insts: Option<wgpu::Buffer>,
    runs: Vec<Run>,
    air: Option<Air>,
    world: wgpu::Buffer,
    world_bind: wgpu::BindGroup,
    lamps: [Lamp; 2],
    sky_bind: wgpu::BindGroup,
    show: wgpu::Buffer,
    show_layout: wgpu::BindGroupLayout,
    linear: wgpu::Sampler,
    around: [[f32; 4]; 9],
    fast: Option<Target>,
    fine: Option<Target>,
    sum: Option<wgpu::TextureView>,
    /// Two, so that one can be drawn while the other comes back.
    outs: [Option<Out>; 2],
    sent: Option<Sent>,
    quality: f32,
}

/// The chip, once it's found. Windows takes half a second to look for it, so that's done once.
static CHIP: Mutex<Option<wgpu::Adapter>> = Mutex::new(None);

/// Looks for the chip, or waits for whoever is already looking.
fn chip() -> Result<wgpu::Adapter, Why> {
    let mut found = CHIP.lock().unwrap_or_else(PoisonError::into_inner);
    if found.is_none() {
        *found = Some(adapter(false)?);
    }
    found.clone().ok_or_else(Why::lost)
}

/// Looks for the graphics chip ahead of time, so that the first picture comes sooner. Not for the app's own thread.
pub fn find_chip() {
    // What's wrong comes out when the scene is opened.
    let _ = std::panic::catch_unwind(|| chip().map(drop));
}

// The live scene often comes out scrambled on Apple's virtual Metal device.
// Keep the normal still-picture path there, even when the adapter reports hardware acceleration.
fn needs_still(backend: wgpu::Backend, name: &str) -> bool {
    backend == wgpu::Backend::Metal && name.starts_with("Apple Paravirtual")
}

/// Whether this computer has a graphics chip the scene can use. A software one is far too slow (157 ms a frame).
fn adapter(software: bool) -> Result<wgpu::Adapter, Why> {
    // Kept until the program ends. It holds the driver's library and no graphics memory. NVIDIA's Linux driver can only be
    // loaded a dozen or so times in one program ("cannot allocate memory in static TLS block"), and then there's no chip.
    static INSTANCE: OnceLock<wgpu::Instance> = OnceLock::new();
    let instance = INSTANCE.get_or_init(|| {
        wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            flags: wgpu::InstanceFlags::empty(),
            backend_options: wgpu::BackendOptions::default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
        })
    });
    let got = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        force_fallback_adapter: software,
        compatible_surface: None,
    }))
    .map_err(|e| Why::NoChip(e.to_string()))?;
    let info = got.get_info();
    if needs_still(info.backend, &info.name) {
        return Err(Why::NoChip(format!("{} uses still pictures", info.name)));
    }
    if info.device_type == wgpu::DeviceType::Cpu && !software {
        return Err(Why::NoChip(format!("{} draws on the processor", info.name)));
    }
    Ok(got)
}

fn half(v: f32) -> u16 {
    let v = v.clamp(0., 65000.);
    if v < 6.104e-5 {
        return (v / 5.960_464_5e-8).round() as u16;
    }
    let bits = v.to_bits() + 0x1000;
    (((bits >> 23) as i32 - 112) as u16) << 10 | ((bits >> 13) & 0x3ff) as u16
}

impl Gpu {
    /// `software` uses the processor instead of a graphics chip. For tests only.
    pub fn new(scene: &dyn Scene, software: bool) -> Result<Gpu, Why> {
        Self::start(scene, software, &|| false)
    }

    /// The same, but between its steps it asks if it's still wanted. All of it can take 2 s, and the program may be
    /// ending: it waits for this.
    pub fn start(scene: &dyn Scene, software: bool, closed: &dyn Fn() -> bool) -> Result<Gpu, Why> {
        let wanted = || if closed() { Err(Why::Failed("it was closed".into())) } else { Ok(()) };
        wanted()?;
        let from = std::time::Instant::now();
        let adapter = if software { adapter(true) } else { chip() }?;
        let found = from.elapsed();
        wanted()?;
        let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("setup scene"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .map_err(|e| {
            // It may be another one the next time, after a new driver for example.
            *CHIP.lock().unwrap_or_else(PoisonError::into_inner) = None;
            Why::NoChip(format!("{} can't do what's needed: {e}", adapter.get_info().name))
        })?;
        let broken = Arc::new(AtomicBool::new(false));
        let flag = broken.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            log::warn!("setup scene: {e}");
            flag.store(true, Ordering::Relaxed);
        }));
        let flag = broken.clone();
        device.set_device_lost_callback(move |_, _| flag.store(true, Ordering::Relaxed));

        let buffer = |size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        // All the shapes in two buffers.
        let (mut vs, mut is, mut meshes, mut balls) = (vec![], vec![], vec![], vec![]);
        for m in scene.meshes() {
            let first = is.len() as u32;
            meshes.push((first..first + m.index.len() as u32, vs.len() as i32));
            let small = |v: f32| (v * 127.).round() as i8;
            vs.extend(
                m.verts
                    .iter()
                    .map(|(p, n, s)| Vert { pos: p.arr(), nor: [small(n.x), small(n.y), small(n.z), *s as i8] }),
            );
            balls.push(ball(&m.verts));
            is.extend_from_slice(&m.index);
        }
        let verts = buffer(size_of_val(&vs[..]) as u64, wgpu::BufferUsages::VERTEX);
        let index = buffer(size_of_val(&is[..]) as u64, wgpu::BufferUsages::INDEX);
        queue.write_buffer(&verts, 0, bytemuck::cast_slice(&vs));
        queue.write_buffer(&index, 0, bytemuck::cast_slice(&is));

        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty,
            count: None,
        };
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let picture = |sample_type| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let color = wgpu::TextureSampleType::Float { filterable: true };
        let filter = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let layout = |entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries })
        };
        let world_layout = layout(&[entry(0, uniform)]);
        let light_layout = layout(&[
            entry(0, picture(wgpu::TextureSampleType::Depth)),
            entry(1, picture(wgpu::TextureSampleType::Depth)),
            entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison)),
            entry(3, picture(color)),
            entry(4, filter),
        ]);
        let show_layout =
            layout(&[entry(0, uniform), entry(1, picture(color)), entry(2, picture(color)), entry(3, filter)]);
        let got = from.elapsed();
        wanted()?;
        let pipes = pipes(&device, &world_layout, &light_layout, &show_layout);
        log::info!("setup scene: chip after {found:?}, device after {got:?}, shaders after {:?}", from.elapsed());
        let took = [found, got, from.elapsed()];
        wanted()?;

        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let compare = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let uniforms = |size: usize| {
            let buf = buffer(size as u64, wgpu::BufferUsages::UNIFORM);
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &world_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
            });
            (buf, bind)
        };
        let lamps = [&look::SUN, &look::SKY].map(|l| {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            let view = texture(&device, [l.map; 2], 1, DEPTH, usage).create_view(&Default::default());
            let (buf, bind) = uniforms(size_of::<World>());
            Lamp { view, buf, bind }
        });
        let room = look::reflections();
        let side = look::SIDE as u32;
        let size = [side, side * look::ROUGH.len() as u32];
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let table = texture(&device, size, 1, HDR, usage);
        let texels: Vec<[u16; 4]> = room.table.iter().map(|c| c.map(half)).collect();
        queue.write_texture(
            table.as_image_copy(),
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 8), rows_per_image: None },
            wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        );
        let table = table.create_view(&Default::default());
        let sky_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &light_layout,
            entries: &[
                bind(0, wgpu::BindingResource::TextureView(&lamps[0].view)),
                bind(1, wgpu::BindingResource::TextureView(&lamps[1].view)),
                bind(2, wgpu::BindingResource::Sampler(&compare)),
                bind(3, wgpu::BindingResource::TextureView(&table)),
                bind(4, wgpu::BindingResource::Sampler(&linear)),
            ],
        });
        let (world, world_bind) = uniforms(size_of::<World>());
        let show = buffer(size_of::<Show>() as u64, wgpu::BufferUsages::UNIFORM);
        if broken.load(Ordering::Relaxed) {
            return Err(Why::Failed("the renderer could not be made".into()));
        }
        Ok(Gpu {
            took,
            spent: Default::default(),
            name: format!("{} ({})", adapter.get_info().name, adapter.get_info().backend),
            device,
            queue,
            broken,
            pipes,
            verts,
            index,
            meshes,
            balls,
            insts: None,
            runs: vec![],
            air: None,
            world,
            world_bind,
            lamps,
            sky_bind,
            show,
            show_layout,
            linear,
            around: room.around,
            fast: None,
            fine: None,
            sum: None,
            outs: [None, None],
            sent: None,
            quality: 1.,
        })
    }

    /// Sends the parts to the chip, sorted so that equal shapes are drawn together, and leaves out what can't be seen.
    fn load(&mut self, scene: &dyn Scene, cam: &Camera) {
        let air = scene.air();
        let shot = cam.shot([0.; 2], [0.; 2]);
        let views = lights(&air).map(|(l, _)| light(&l, air.optics.reach, 0., 0.).0);
        let mut parts: Vec<(Key, Drawn)> = scene
            .drawn()
            .into_iter()
            .filter_map(|d| {
                let class = match d.paint.kind {
                    Kind::Glass | Kind::Flake | Kind::Wake => Class::Glass,
                    Kind::Beam | Kind::Halo | Kind::Pool => Class::Light,
                    _ if d.casts => Class::Casts,
                    _ => Class::Solid,
                };
                let (mid, r) = self.balls[d.mesh];
                let mid = d.at.point(mid);
                let r = r * d.at.most() + if d.paint.kind == Kind::Cloth { 0.4 } else { 0.05 };
                let always = matches!(d.paint.kind, Kind::Flake | Kind::Water);
                let shade = |v: &M4| {
                    let p = v.point(mid);
                    class == Class::Casts && p.x.abs().max(p.y.abs()) < 1. + r / air.optics.reach
                };
                let seen = Seen([always || shot.sees(mid, r), shade(&views[0]), shade(&views[1])]);
                (seen.0 != [false; 3]).then_some(((class, d.mesh, seen), d))
            })
            .collect();
        parts.sort_by_key(|(k, _)| *k);
        self.air = Some(air);
        self.runs.clear();
        let mut data = Vec::with_capacity(parts.len());
        for (key, d) in parts {
            let i = data.len() as u32;
            match self.runs.last_mut() {
                Some(r) if r.key == key => r.many.end = i + 1,
                _ => self.runs.push(Run { key, many: i..i + 1 }),
            }
            let (m, p) = (&d.at.0, &d.paint);
            data.push(Inst {
                rows: [0, 1, 2].map(|r| [m[0][r], m[1][r], m[2][r], m[3][r]]),
                color: [p.color[0], p.color[1], p.color[2], p.alpha],
                skin: [p.rough, p.coat, p.coat_rough, p.kind as u8 as f32],
                glow: [p.glow[0], p.glow[1], p.glow[2], p.metal],
            });
        }
        let size = size_of_val(&data[..]) as u64;
        if self.insts.as_ref().is_none_or(|b| b.size() < size) {
            self.insts = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: size + size / 4,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(b) = &self.insts {
            self.queue.write_buffer(b, 0, bytemuck::cast_slice(&data));
        }
    }

    /// The scene once into `target`. `sample` counts the soft samples; None is the moving picture.
    fn scene(&self, enc: &mut wgpu::CommandEncoder, cam: &Camera, target: &Target, sample: Option<u32>) {
        let (r, turn) = match sample {
            Some(i) => (((i as f32 + 0.5) / SOFT as f32).sqrt(), i as f32 * 2.399_96),
            None => (0., 0.),
        };
        let (s, c) = turn.sin_cos();
        let shift = match sample {
            Some(i) => [
                ((i as f32 * 0.754_877).fract() - 0.5) / target.size[0] as f32,
                ((i as f32 * 0.569_84).fract() - 0.5) / target.size[1] as f32,
            ],
            None => [0., 0.],
        };
        let Some(air) = &self.air else { return };
        let Optics { haze, lens, reach, cone, edge, dazzle, .. } = air.optics;
        let shot = cam.shot([c * r * lens, s * r * lens], shift);
        let l = &air.look;
        let [(sun, sun_color), (sky, sky_color)] = lights(air);
        let (sun_view, sun_dir) = light(&sun, reach, r, turn);
        let (sky_view, sky_dir) = light(&sky, reach, r, turn + 1.3);
        let four = |v: V3, w: f32| [v.x, v.y, v.z, w];
        let mut stuffs = [([0.; 3], [0.; 4]); STUFF];
        stuffs.iter_mut().enumerate().for_each(|(i, s)| *s = stuff(i));
        for (s, c) in [(Stuff::Sand, l.sand), (Stuff::Hill, l.hill), (Stuff::Far, l.far)] {
            stuffs[s as usize].0 = c.arr();
        }
        let world = World {
            proj_view: shot.proj_view.0,
            sun_view: sun_view.0,
            sky_view: sky_view.0,
            eye: four(shot.eye, l.room),
            right: four(shot.right, shot.far + haze[0]),
            up: four(shot.up, shot.far + haze[1]),
            sun_dir: four(sun_dir, look::EDGE[0] / sun.map as f32),
            sun_color: four(sun_color, 0.),
            sky_dir: four(sky_dir, look::EDGE[1] / sky.map as f32),
            sky_color: four(sky_color, dazzle),
            rays: shot.rays,
            around: self.around,
            top: four(l.top, l.stars),
            low: four(l.low, l.snow),
            horizon: four(l.horizon, l.fall),
            glow: four(l.glow, l.glowing),
            deep: four(l.deep, air.isles.len().min(ISLES) as f32),
            mid: four(l.mid, air.posts.len().min(POSTS) as f32),
            pale: four(l.pale, air.lamps.len().min(LAMPS) as f32),
            foam: four(l.foam, edge),
            ray_at: four(air.ray.from, air.ray.power),
            ray_to: four(air.ray.to, cone[0]),
            sea: [air.turn * std::f32::consts::TAU, air.pan, air.ice, cone[1]],
            isles: fill(air.isles.iter().copied()),
            posts: fill(air.posts.iter().map(|p| [p.at[0], p.tall, p.at[1], p.half])),
            paints: fill(air.posts.iter().map(|p| [p.color[0], p.color[1], p.color[2], 0.])),
            lamps: fill(air.lamps.iter().copied()),
            stuff: stuffs.map(|(c, s)| [c[0], c[1], c[2], s[3]]),
            skins: stuffs.map(|(_, s)| [s[0], s[1], s[2], 0.]),
        };
        self.queue.write_buffer(&self.world, 0, bytemuck::bytes_of(&world));
        for (i, (lamp, view)) in self.lamps.iter().zip([sun_view, sky_view]).enumerate() {
            let w = World { proj_view: view.0, ..world };
            self.queue.write_buffer(&lamp.buf, 0, bytemuck::bytes_of(&w));
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                depth_stencil_attachment: Some(depth(&lamp.view, wgpu::StoreOp::Store)),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipes.shadow);
            pass.set_bind_group(0, &lamp.bind, &[]);
            self.draw_runs(&mut pass, |(_, _, s)| s.0[i + 1]);
        }
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.many.as_ref().unwrap_or(&target.view),
                resolve_target: target.many.as_ref().map(|_| &target.view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: if target.many.is_some() { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store },
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(depth(&target.depth, wgpu::StoreOp::Discard)),
            ..Default::default()
        });
        pass.set_bind_group(0, &self.world_bind, &[]);
        pass.set_bind_group(1, &self.sky_bind, &[]);
        let which = usize::from(target.many.is_none());
        pass.set_pipeline(&self.pipes.sky[which]);
        pass.draw(0..3, 0..1);
        let [solid, glass, light] = &self.pipes.parts[which];
        pass.set_pipeline(solid);
        self.draw_runs(&mut pass, |(c, _, s)| *c <= Class::Solid && s.0[0]);
        pass.set_pipeline(glass);
        self.draw_runs(&mut pass, |(c, _, s)| *c == Class::Glass && s.0[0]);
        pass.set_pipeline(light);
        self.draw_runs(&mut pass, |(c, _, s)| *c == Class::Light && s.0[0]);
    }

    fn draw_runs(&self, pass: &mut wgpu::RenderPass<'_>, which: impl Fn(&Key) -> bool) {
        let Some(insts) = &self.insts else { return };
        pass.set_vertex_buffer(0, self.verts.slice(..));
        pass.set_vertex_buffer(1, insts.slice(..));
        pass.set_index_buffer(self.index.slice(..), wgpu::IndexFormat::Uint32);
        for r in self.runs.iter().filter(|r| which(&r.key)) {
            let (index, base) = &self.meshes[r.key.1];
            pass.draw_indexed(index.clone(), *base, r.many.clone());
        }
    }

    fn whole(&self, enc: &mut wgpu::CommandEncoder, pipe: &wgpu::RenderPipeline, to: Whole<'_>) {
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.show_layout,
            entries: &[
                bind(0, self.show.as_entire_binding()),
                bind(1, wgpu::BindingResource::TextureView(to.a)),
                bind(2, wgpu::BindingResource::TextureView(to.b)),
                bind(3, wgpu::BindingResource::Sampler(&self.linear)),
            ],
        });
        let load = if to.keep { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(wgpu::Color::BLACK) };
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: to.out,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.set_blend_constant(wgpu::Color { r: to.part, g: to.part, b: to.part, a: to.part });
        pass.draw(0..3, 0..1);
    }

    fn encoder(&self) -> wgpu::CommandEncoder {
        self.device.create_command_encoder(&Default::default())
    }

    /// Finishes the picture and starts bringing it back. Returns the one sent before it, which had the time since then to
    /// get ready: a chip saves power between pictures, and then it needs most of that time.
    fn send(&mut self, size: [u32; 2], mixed: f32, mid: [f32; 2], told: (Names, Map)) -> Result<Option<Frame>, Why> {
        let slot = self.sent.as_ref().map_or(0, |s| 1 - s.slot);
        if self.outs[slot].as_ref().is_none_or(|o| o.size != size) {
            let row = (size[0] * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
            let tex = texture(&self.device, size, 1, OUT, usage);
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: row as u64 * size[1] as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.outs[slot] = Some(Out { view: tex.create_view(&Default::default()), tex, buf, size, row });
        }
        let show = Show { mid, mixed, exposure: look::EXPOSURE, vignette: look::VIGNETTE, pad: [0.; 3] };
        self.queue.write_buffer(&self.show, 0, bytemuck::bytes_of(&show));
        let (Some(out), Some(fast)) = (&self.outs[slot], &self.fast) else { return Err(Why::lost()) };
        let sum = self.sum.as_ref().unwrap_or(&fast.view);
        let mut enc = self.encoder();
        self.whole(
            &mut enc,
            &self.pipes.finish,
            Whole { a: &fast.view, b: sum, out: &out.view, keep: false, part: 1. },
        );
        enc.copy_texture_to_buffer(
            out.tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &out.buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(out.row), rows_per_image: None },
            },
            wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        );
        let index = self.queue.submit([enc.finish()]);
        let ok = Arc::new(AtomicBool::new(false));
        let done = ok.clone();
        out.buf.map_async(wgpu::MapMode::Read, .., move |r| done.store(r.is_ok(), Ordering::Release));
        let before = self.sent.replace(Sent { slot, told, index, ok });
        before.map(|s| self.bring(s)).transpose()
    }

    fn bring(&mut self, sent: Sent) -> Result<Frame, Why> {
        let wait = wgpu::PollType::Wait {
            submission_index: Some(sent.index),
            timeout: Some(std::time::Duration::from_secs(5)),
        };
        let from = std::time::Instant::now();
        let polled = self.device.poll(wait).is_ok();
        let waited = from.elapsed();
        if !polled || !sent.ok.load(Ordering::Acquire) || self.broken.load(Ordering::Relaxed) {
            return Err(Why::lost());
        }
        let Some(out) = &self.outs[sent.slot] else { return Err(Why::lost()) };
        let wide = out.size[0] as usize * 4;
        let mut bgra = Vec::with_capacity(wide * out.size[1] as usize);
        {
            let all = out.buf.get_mapped_range(..);
            for row in all.chunks(out.row as usize) {
                bgra.extend_from_slice(&row[..wide]);
            }
        }
        out.buf.unmap();
        self.spent = [waited, from.elapsed() - waited];
        let (names, map) = sent.told;
        Ok(Frame { w: out.size[0], h: out.size[1], bgra, names, map })
    }

    fn target(&self, size: [u32; 2], edges: u32) -> Target {
        let (draw, read) = (wgpu::TextureUsages::RENDER_ATTACHMENT, wgpu::TextureUsages::TEXTURE_BINDING);
        let view = |n, format, usage| texture(&self.device, size, n, format, usage).create_view(&Default::default());
        Target {
            view: view(1, HDR, draw | read),
            many: (edges > 1).then(|| view(edges, HDR, draw)),
            depth: view(edges, DEPTH, draw),
            size,
        }
    }

    fn size(&self, view: &View, sharp: f32) -> [u32; 2] {
        let most = self.device.limits().max_texture_dimension_2d as f32;
        let k = view.scale.min(sharp).min(WIDEST.min(most) / view.w.max(view.h));
        [view.w, view.h].map(|v| ((v * k).round() as u32).max(2))
    }
}

struct Whole<'a> {
    a: &'a wgpu::TextureView,
    b: &'a wgpu::TextureView,
    out: &'a wgpu::TextureView,
    keep: bool,
    part: f64,
}

impl Draw for Gpu {
    fn draw(&mut self, scene: &dyn Scene, cam: &Camera, view: &View, pass: Pass) -> Result<Option<Frame>, Why> {
        let size = self.size(view, MOVING * self.quality);
        if self.fast.as_ref().is_none_or(|t| t.size != size) {
            self.fast = Some(self.target(size, EDGES));
        }
        let first = !matches!(pass, Pass::Soft { from: 1.., .. });
        let shot = cam.shot([0.; 2], [0.; 2]);
        let names = scene.names().into_iter().map(|(s, at)| (s, shot.see(at))).collect();
        let told = (names, Map::new(scene.marks(&shot)));
        if first {
            self.load(scene, cam);
            if let Some(fast) = &self.fast {
                let mut enc = self.encoder();
                self.scene(&mut enc, cam, fast, None);
                self.queue.submit([enc.finish()]);
            }
        }
        let Pass::Soft { from, many, mixed } = pass else {
            return self.send(size, 0., shot.mid, told);
        };
        let size = self.size(view, 2.);
        if self.fine.as_ref().is_none_or(|t| t.size != size) {
            self.fine = Some(self.target(size, 1));
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
            self.sum = Some(texture(&self.device, size, 1, HDR, usage).create_view(&Default::default()));
        }
        if let (Some(fine), Some(sum), Some(fast)) = (&self.fine, &self.sum, &self.fast) {
            for i in from..from + many {
                let mut enc = self.encoder();
                self.scene(&mut enc, cam, fine, Some(i));
                let part = 1. / (i as f64 + 1.);
                self.whole(
                    &mut enc,
                    &self.pipes.stack,
                    Whole { a: &fast.view, b: &fine.view, out: sum, keep: i > 0, part },
                );
                self.queue.submit([enc.finish()]);
            }
        }
        self.send(size, mixed, shot.mid, told)
    }

    fn last(&mut self) -> Result<Option<Frame>, Why> {
        self.sent.take().map(|s| self.bring(s)).transpose()
    }

    fn end(&mut self) -> bool {
        if self.broken.load(Ordering::Relaxed) {
            return false;
        }
        // The driver gives memory back only once its last work is done.
        let wait = wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(3)) };
        if self.device.poll(wait).is_err() {
            return false;
        }
        self.device.destroy();
        true
    }

    fn slower(&mut self) -> bool {
        if self.quality <= LEAST {
            return false;
        }
        self.quality = (self.quality * 0.8).max(LEAST);
        true
    }
}

/// The middle of a shape and how far it reaches from there.
fn ball(verts: &[(V3, V3, u8)]) -> (V3, f32) {
    let ends = |f: fn(f32, f32) -> f32, from: f32| {
        verts.iter().fold(v3(from, from, from), |a, (p, _, _)| v3(f(a.x, p.x), f(a.y, p.y), f(a.z, p.z)))
    };
    let mid = (ends(f32::min, f32::MAX) + ends(f32::max, f32::MIN)) * 0.5;
    (mid, verts.iter().map(|(p, _, _)| (*p - mid).len()).fold(0., f32::max))
}

/// As many as there's room for, and nothing in the rest.
fn fill<const N: usize>(mut from: impl Iterator<Item = [f32; 4]>) -> [[f32; 4]; N] {
    std::array::from_fn(|_| from.next().unwrap_or_default())
}

/// The two lights at this hour, with their colors.
fn lights(air: &Air) -> [(look::Light, V3); 2] {
    let l = &air.look;
    [
        (look::Light { dir: l.from, wide: air.optics.soft, ..look::SUN }, l.sun * l.power),
        (look::SKY, l.sky * l.sky_power),
    ]
}

/// The light's own view, and the way to it, with the light moved `r` of its width at the angle `turn`.
fn light(l: &look::Light, reach: f32, r: f32, turn: f32) -> (M4, V3) {
    let base = l.dir.unit() * l.far;
    let ahead = -base.unit();
    let a = v3(0., 1., 0.).cross(ahead).unit();
    let b = ahead.cross(a);
    let (s, c) = turn.sin_cos();
    let off = base + a * (c * r * l.wide) + b * (s * r * l.wide);
    let view = M4::ortho(reach, 1., 34.) * M4::look(look::LIT_AT + off, look::LIT_AT);
    (view, off.unit())
}

fn texture(
    device: &wgpu::Device,
    size: [u32; 2],
    edges: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: edges,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn bind(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource }
}

fn depth(view: &wgpu::TextureView, store: wgpu::StoreOp) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.), store }),
        stencil_ops: None,
    }
}

fn pipes(
    device: &wgpu::Device,
    world: &wgpu::BindGroupLayout,
    light: &wgpu::BindGroupLayout,
    show: &wgpu::BindGroupLayout,
) -> Pipes {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("setup scene"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
    });
    let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: groups,
            immediate_size: 0,
        })
    };
    let (alone, lit, flat) = (layout(&[Some(world)]), layout(&[Some(world), Some(light)]), layout(&[Some(show)]));
    let corner = wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm8x4];
    let part = wgpu::vertex_attr_array![
        2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4
    ];
    let buffers = [
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Vert>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &corner,
        },
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Inst>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &part,
        },
    ];
    struct Spec<'a> {
        layout: &'a wgpu::PipelineLayout,
        vs: &'a str,
        fs: Option<&'a str>,
        format: wgpu::TextureFormat,
        blend: Option<wgpu::BlendState>,
        /// Whether it writes depth; None has no depth at all.
        depth: Option<bool>,
        /// Whether it draws parts; if not, it fills the picture.
        parts: bool,
        edges: u32,
    }
    let make = &|s: Spec<'_>| {
        let target =
            [Some(wgpu::ColorTargetState { format: s.format, blend: s.blend, write_mask: wgpu::ColorWrites::ALL })];
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(s.fs.unwrap_or(s.vs)),
            layout: Some(s.layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(s.vs),
                buffers: if s.parts { &buffers } else { &[] },
                compilation_options: Default::default(),
            },
            fragment: s.fs.map(|f| wgpu::FragmentState {
                module: &shader,
                entry_point: Some(f),
                targets: &target,
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: s.depth.map(|write| wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(write),
                depth_compare: Some(if s.parts {
                    wgpu::CompareFunction::LessEqual
                } else {
                    wgpu::CompareFunction::Always
                }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: s.edges, mask: !0, alpha_to_coverage_enabled: false },
            multiview_mask: None,
            cache: None,
        })
    };
    let mix = |src, dst| {
        let c = wgpu::BlendComponent { src_factor: src, dst_factor: dst, operation: wgpu::BlendOperation::Add };
        Some(wgpu::BlendState { color: c, alpha: c })
    };
    use wgpu::BlendFactor::{Constant, One, OneMinusConstant, OneMinusSrcAlpha, SrcAlpha};
    let part = &|edges, (blend, write)| {
        make(Spec {
            layout: &lit,
            vs: "part",
            fs: Some("paint"),
            format: HDR,
            blend,
            depth: Some(write),
            parts: true,
            edges,
        })
    };
    let whole = |fs, format, blend| {
        make(Spec { layout: &flat, vs: "whole", fs: Some(fs), format, blend, depth: None, parts: false, edges: 1 })
    };
    let shadow = Spec {
        layout: &alone,
        vs: "shadow",
        fs: None,
        format: HDR,
        blend: None,
        depth: Some(true),
        parts: true,
        edges: 1,
    };
    // All at once: Windows takes over 0.1 s to compile each one.
    std::thread::scope(|on| {
        let parts = [EDGES, 1].map(|edges| {
            [(None, true), (mix(SrcAlpha, OneMinusSrcAlpha), false), (mix(SrcAlpha, One), false)]
                .map(|how| on.spawn(move || part(edges, how)))
        });
        let alone = &alone;
        let sky = [EDGES, 1].map(|edges| {
            let sky = Spec {
                layout: alone,
                vs: "whole",
                fs: Some("sky"),
                format: HDR,
                blend: None,
                depth: Some(false),
                parts: false,
                edges,
            };
            on.spawn(move || make(sky))
        });
        let stack = on.spawn(|| whole("stack", HDR, mix(Constant, OneMinusConstant)));
        let finish = on.spawn(|| whole("finish", OUT, None));
        let shadow = make(shadow);
        Pipes {
            sky: sky.map(done),
            shadow,
            parts: parts.map(|p| p.map(done)),
            stack: done(stack),
            finish: done(finish),
        }
    })
}

/// What a thread made. If it panicked, so does this one, and the stage falls back to the still pictures.
fn done<T>(t: std::thread::ScopedJoinHandle<'_, T>) -> T {
    t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_virtual_apple_metal_uses_stills() {
        use wgpu::Backend::{Metal, Vulkan};
        assert!(needs_still(Metal, "Apple Paravirtual device"));
        assert!(!needs_still(Metal, "Apple M4 Pro"));
        assert!(!needs_still(Metal, "AMD Radeon Pro 5500M"));
        assert!(!needs_still(Vulkan, "Apple Paravirtual device"));
    }

    #[test]
    fn half_floats() {
        assert_eq!([0., 1., 0.5, 2., 5.5].map(half), [0, 0x3c00, 0x3800, 0x4000, 0x4580]);
        assert_eq!(half(1e-7), 2);
    }
}
