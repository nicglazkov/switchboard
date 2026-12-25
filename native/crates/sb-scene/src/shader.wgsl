// Everything the graphics chip runs. Light and color work is the same as in the preview (three.js physical material).

struct World {
    proj_view: mat4x4<f32>,
    sun_view: mat4x4<f32>,
    sky_view: mat4x4<f32>,
    eye: vec4<f32>,          // w: how strong the room is
    right: vec4<f32>,        // w: haze from
    up: vec4<f32>,           // w: haze to
    sun_dir: vec4<f32>,      // w: one step in the sun's shadow picture
    sun_color: vec4<f32>,    // w: how wide the sun's shadow edges are
    sky_dir: vec4<f32>,      // w: one step in the sky's shadow picture
    sky_color: vec4<f32>,    // w: and the sky's
    haze: vec4<f32>,
    around: array<vec4<f32>, 9>,
    isles: array<vec4<f32>, 3>,   // x, z, radius, how flat
    towers: array<vec4<f32>, 3>,  // x, y, z, size
    tops: array<vec4<f32>, 3>,    // how high, how bright its lamp
    sea: vec4<f32>,               // how far into the sway (an angle), pan
};

@group(0) @binding(0) var<uniform> world: World;
@group(1) @binding(0) var sun_map: texture_depth_2d;
@group(1) @binding(1) var sky_map: texture_depth_2d;
@group(1) @binding(2) var compare: sampler_comparison;
@group(1) @binding(3) var room: texture_2d<f32>;
@group(1) @binding(4) var smooth_: sampler;

struct Part {
    @location(0) pos: vec3<f32>,
    @location(1) nor: vec3<f32>,
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) color: vec4<f32>,
    @location(6) skin: vec4<f32>,   // rough, coat, coat rough, kind
    @location(7) glow: vec4<f32>,
};

struct Seen {
    @builtin(position) clip: vec4<f32>,
    @location(0) at: vec3<f32>,
    @location(1) nor: vec3<f32>,
    @location(2) here: vec3<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) skin: vec4<f32>,
    @location(5) @interpolate(flat) glow: vec4<f32>,
};

const PI = 3.14159265;
const SCREEN = 1.;
const BEAM = 3.;
const HALO = 4.;
const WATER = 5.;
const CLOTH = 6.;

/// How far cloth swings out at x: glow is how much, where in the swing, and how much it sags.
fn wave(x: f32, glow: vec4<f32>) -> f32 {
    return sin(x * 4.2 - glow.y) * glow.x * min(1., x * 1.5);
}

fn placed(p: Part) -> vec3<f32> {
    var q = vec4(p.pos, 1.);
    if (p.skin.w == CLOTH) { q.z = wave(q.x, p.glow); q.y -= p.glow.z * q.x * q.x / 1.5; }
    return vec3(dot(p.m0, q), dot(p.m1, q), dot(p.m2, q));
}

@vertex
fn part(p: Part) -> Seen {
    var o: Seen;
    o.at = placed(p);
    if (p.skin.w == HALO) {
        let mid = vec3(p.m0.w, p.m1.w, p.m2.w);
        let size = length(vec3(p.m0.x, p.m1.x, p.m2.x));
        o.at = mid + (world.right.xyz * p.pos.x + world.up.xyz * p.pos.y) * size;
    }
    // The normal of a stretched part: the cross products of its axes.
    var n = p.nor;
    if (p.skin.w == CLOTH) {
        n = vec3((wave(max(p.pos.x - .01, 0.), p.glow) - wave(p.pos.x + .01, p.glow)) / .02, 0., 1.);
    }
    let x = vec3(p.m0.x, p.m1.x, p.m2.x);
    let y = vec3(p.m0.y, p.m1.y, p.m2.y);
    let z = vec3(p.m0.z, p.m1.z, p.m2.z);
    o.nor = cross(y, z) * n.x + cross(z, x) * n.y + cross(x, y) * n.z;
    o.clip = world.proj_view * vec4(o.at, 1.);
    o.here = p.pos;
    o.color = p.color;
    o.skin = p.skin;
    o.glow = p.glow;
    return o;
}

@vertex
fn shadow(p: Part) -> @builtin(position) vec4<f32> {
    return world.proj_view * vec4(placed(p), 1.);
}

fn lit_by(map: texture_depth_2d, view: mat4x4<f32>, px: f32, at: vec3<f32>, n: vec3<f32>) -> f32 {
    let p = view * vec4(at + n * .014, 1.);
    let uv = vec2(p.x * .5 + .5, .5 - p.y * .5);
    let z = p.z - .0004;
    var sum = textureSampleCompareLevel(map, compare, uv, z);
    for (var r = .5; r < 1.1; r += .5) {
        for (var i = -1; i <= 1; i++) {
            for (var j = -1; j <= 1; j++) {
                if (i != 0 || j != 0) {
                    sum += textureSampleCompareLevel(map, compare, uv + vec2(f32(i), f32(j)) * px * r, z);
                }
            }
        }
    }
    let inside = all(uv > vec2(0.)) && all(uv < vec2(1.)) && p.z < 1.;
    return select(1., sum / 17., inside);
}

fn matte(n: vec3<f32>) -> vec3<f32> {
    let a = world.around;
    return max(vec3(0.), a[0].rgb + a[1].rgb * n.y + a[2].rgb * n.z + a[3].rgb * n.x + a[4].rgb * (n.x * n.y)
        + a[5].rgb * (n.y * n.z) + a[6].rgb * (3. * n.z * n.z - 1.) + a[7].rgb * (n.x * n.z)
        + a[8].rgb * (n.x * n.x - n.y * n.y)) * world.eye.w;
}

fn table(uv: vec2<f32>, level: f32) -> vec3<f32> {
    let side = 32.;
    let v = clamp(uv.y * side, .5, side - .5) + level * side;
    return textureSampleLevel(room, smooth_, vec2(uv.x, v / (side * 6.)), 0.).rgb;
}

fn reflected(d: vec3<f32>, rough: f32) -> vec3<f32> {
    let p = d / (abs(d.x) + abs(d.y) + abs(d.z));
    let t = max(-p.z, 0.);
    let uv = vec2(p.x + select(-t, t, p.x >= 0.), p.y + select(-t, t, p.y >= 0.)) * .5 + .5;
    // The roughness of each square in the table.
    var k = 0.;
    if (rough < .3) { k = rough / .15; }
    else if (rough < .5) { k = 2. + (rough - .3) / .2; }
    else { k = 3. + (rough - .5) / .25; }
    let l = min(floor(k), 4.);
    return mix(table(uv, l), table(uv, l + 1.), clamp(k - l, 0., 1.)) * world.eye.w;
}

fn shine(l: vec3<f32>, v: vec3<f32>, n: vec3<f32>, rough: f32) -> f32 {
    let a = rough * rough;
    let a2 = a * a;
    let h = normalize(l + v);
    let nl = clamp(dot(n, l), 0., 1.);
    let nv = clamp(dot(n, v), 0., 1.);
    let nh = clamp(dot(n, h), 0., 1.);
    let vh = clamp(dot(v, h), 0., 1.);
    let d = nh * nh * (a2 - 1.) + 1.;
    let vis = .5 / max(nl * sqrt(a2 + (1. - a2) * nv * nv) + nv * sqrt(a2 + (1. - a2) * nl * nl), 1e-6);
    let f = .04 + .96 * exp2((-5.55473 * vh - 6.98316) * vh);
    return f * vis * a2 / (PI * d * d);
}

/// How much of the room a coat reflects: scale and bias.
fn split(nv: f32, rough: f32) -> vec2<f32> {
    let r = rough * vec4(-1., -.0275, -.572, .022) + vec4(1., .0425, 1.04, -.04);
    let a = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
    return vec2(-1.04, 1.04) * a + r.zw;
}

fn bar(p: vec2<f32>, at: vec2<f32>, size: vec2<f32>, soft: f32) -> f32 {
    let r = size.y * .5;
    let q = p - at - vec2(r, r);
    let d = length(vec2(q.x - clamp(q.x, 0., size.x - 2. * r), q.y)) - r;
    return clamp(.5 - d / soft, 0., 1.);
}

/// The list on the phone, drawn from numbers.
fn screen(here: vec2<f32>, soft: f32) -> vec3<f32> {
    let p = vec2(here.x / .54 + .5, (.58 - here.y) / .54) * 12.;
    var c = vec3(.905, .930, .973);
    c = mix(c, vec3(.0060, .0497, .4233), bar(p, vec2(1., 1.), vec2(4.4, .7), soft));
    var wide = array<f32, 6>(7.4, 5.6, 8., 4.8, 6.6, 7.4);
    for (var i = 0; i < 6; i++) {
        let y = 2.8 + f32(i) * 1.75;
        let dot_ = select(vec3(.397, .565, .838), vec3(1., .337, .027), i == 0);
        c = mix(c, dot_, clamp(.5 - (length(p - vec2(1.4, y + .35)) - .4) / soft, 0., 1.));
        c = mix(c, vec3(.546, .617, .730), bar(p, vec2(2.4, y), vec2(wide[i], .7), soft));
    }
    return c;
}

/// The slope of the water: four swells that cross, slower ones first.
fn swell(p: vec2<f32>) -> vec2<f32> {
    let t = world.sea.x;
    let far = 1. / (1. + .006 * dot(p, p));
    return vec2(.94, .34) * .020 * cos(dot(p, vec2(.94, .34)) * 1.3 + t)
        + vec2(-.50, .87) * .017 * cos(dot(p, vec2(-.50, .87)) * 2.1 + t + 1.7)
        + vec2(.24, -.97) * .014 * cos(dot(p, vec2(.24, -.97)) * 3.7 - t * 2. + .6) * far
        + vec2(.77, .64) * .010 * cos(dot(p, vec2(.77, .64)) * 6.1 + t * 2. + 4.1) * far;
}

/// How far it is to the closest island.
fn shore(p: vec2<f32>) -> f32 {
    var d = 99.;
    for (var i = 0; i < 3; i++) {
        let isle = world.isles[i];
        d = min(d, (length((p - isle.xy) / vec2(1., isle.w)) - isle.z) * mix(1., isle.w, .5));
    }
    return d;
}

const DEEP = vec3(.1413, .3325, .7682);
const MID = vec3(.1812, .3916, .8148);
const PALE = vec3(.3968, .6105, .9216);
const FOAM = vec3(.8963, .9387, 1.);
const CREAM = vec3(.8796, .8632, .8148);
const COBALT = vec3(.0060, .0497, .4233);
const WARM = vec3(1., .6939, .3515);

/// The color of the water, and how much of it is foam.
fn water(p: vec2<f32>, slope: vec2<f32>, px: f32) -> vec4<f32> {
    let t = world.sea.x;
    let d = shore(p);
    var c = mix(MID, DEEP, smoothstep(.5, 13., d)) * (1. + dot(slope, vec2(.6, .8)) * 1.6);
    c = mix(c, PALE, .75 * exp(-max(d, 0.) * 2.1));
    let aa = px + .012;
    let wob = .022 * sin(p.x * 5.1 + p.y * 3.3 + t) + .016 * sin(p.x * 9.7 - p.y * 7.9 - t);
    let breath = .03 * sin(t);
    let line = 1. - smoothstep(.085 - aa, .085 + aa, d + wob - breath);
    let o = d + wob * 1.8 + breath;
    let outer = (smoothstep(.25 - aa, .25 + aa, o) - smoothstep(.275 - aa, .275 + aa, o))
        * (.5 + .5 * sin(p.x * 2.3 + p.y * 1.7));
    let foam = clamp(line * 1.2566 + outer * .5, 0., 1.);
    return vec4(mix(c, FOAM, foam), foam);
}

/// The towers and their lamps in the water.
fn mirrored(under: vec3<f32>, at: vec3<f32>, eye: vec3<f32>, slope: vec2<f32>, foam: f32) -> vec3<f32> {
    var c = under;
    let ray = reflect(eye, normalize(vec3(-slope.x * 1.5, 1., -slope.y * 1.5)));
    let glance = .10 + .55 * pow(1. - clamp(-eye.y, 0., 1.), 3.);
    let flat_ = max(length(ray.xz), .001);
    let dir = ray.xz / flat_;
    let edge = shore(at.xz - vec2(world.sea.y, 0.));
    for (var i = 0; i < 3; i++) {
        let t = world.towers[i];
        let top = world.tops[i].x;
        let to = t.xz + vec2(world.sea.y, 0.) - at.xz;
        let along = dot(to, dir);
        let away = abs(dot(to, vec2(-dir.y, dir.x)));
        let h = (along / flat_ * ray.y - t.y) / t.w;
        var r = .5 - h * .076;
        if (h > 2.86) { r = .42 * clamp((3.3 - h) / .4, 0., 1.); } else if (h > 2.3) { r = .34; }
        r *= t.w;
        let ahead = step(0., along);
        let soft = .14 + .05 * max(along, 0.);
        let hit = (1. - smoothstep(r - soft, r + soft, away)) * ahead * smoothstep(-.1, .3, h)
            * (1. - smoothstep(top * .35, top * .95, h)) * (1. - foam) * smoothstep(0., .5, edge);
        let blue = max(max(smoothstep(.5, .74, h) - smoothstep(.9, 1.14, h),
            smoothstep(1.38, 1.62, h) - smoothstep(1.78, 2.02, h)), smoothstep(2.7, 2.95, h));
        c = mix(c, mix(CREAM, COBALT, blue) * .8, hit * glance * .55);
        let o = vec2(away, h - 2.62) / vec2(.55, .9);
        c += WARM * world.tops[i].y * (1. - foam * .5)
            * (ahead * exp(-dot(o, o)) * glance * .45 + .1 * exp(-dot(to, to) / (7. * t.w * t.w)));
    }
    return c;
}

@fragment
fn paint(s: Seen, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let kind = s.skin.w;
    let soft = max(fwidth(s.here.x), fwidth(s.here.y));
    let raw = normalize(s.nor);
    let dn = max(abs(dpdx(raw)), abs(dpdy(raw)));
    let px = fwidth(shore(s.at.xz - vec2(world.sea.y, 0.)));
    let v = normalize(world.eye.xyz - s.at);
    if (kind == HALO) {
        let r = length(s.here.xy) * 2.;
        let a = select(select(mix(.08, 0., (r - .6) / .4), mix(.42, .08, (r - .25) / .35), r < .6), mix(1., .42, r / .25), r < .25);
        return vec4(s.color.rgb, max(a, 0.) * s.color.a);
    }
    if (kind == BEAM) {
        // The side toward the eye only, so the cone counts once. Its edges fade to nothing.
        if (!front) { return vec4(0.); }
        let t = clamp((s.here.x - .1) / 6.6, 0., 1.);
        let a = pow(abs(dot(raw, v)), 1.8) * pow(max(1. - t, 0.), 1.9) * smoothstep(0., .03, t);
        return vec4(mix(vec3(1., .80, .50), vec3(1., .95, .84), smoothstep(0., .35, t)), a * s.color.a);
    }
    var n = select(-raw, raw, front);
    var color = s.color.rgb;
    var slope = vec2(0.);
    var foam = 0.;
    var strength = 1.;
    if (kind == WATER) {
        let p = s.at.xz - vec2(world.sea.y, 0.);
        slope = swell(p);
        let w = water(p, slope, px);
        color = w.rgb;
        foam = w.a;
        n = normalize(vec3(-slope.x, 1., -slope.y));
        strength = .9;
    }
    let bump = max(dn.x, max(dn.y, dn.z));
    let rough = min(max(s.skin.x, .0525) + bump, 1.);
    let coat = s.skin.y;
    let coat_rough = min(max(s.skin.z, .0525) + bump, 1.);
    let nv = clamp(dot(n, v), 0., 1.);
    let r = reflect(-v, n);

    // The two lights.
    var body = vec3(0.);
    var top = vec3(0.);
    let sun = world.sun_color.rgb * clamp(dot(n, world.sun_dir.xyz), 0., 1.)
        * lit_by(sun_map, world.sun_view, world.sun_dir.w, s.at, n);
    let sky = world.sky_color.rgb * clamp(dot(n, world.sky_dir.xyz), 0., 1.)
        * lit_by(sky_map, world.sky_view, world.sky_dir.w, s.at, n);
    body += sun * (color / PI + shine(world.sun_dir.xyz, v, n, rough));
    body += sky * (color / PI + shine(world.sky_dir.xyz, v, n, rough));
    top += sun * shine(world.sun_dir.xyz, v, n, coat_rough) + sky * shine(world.sky_dir.xyz, v, n, coat_rough);

    // The room.
    let ab = split(nv, rough);
    let once = .04 * ab.x + ab.y;
    let rest = 1. - (ab.x + ab.y);
    let avg = .04 + .96 * .047619;
    let more = once * avg / (1. - rest * avg) * rest;
    let around = matte(n) * strength;
    body += reflected(normalize(mix(r, n, rough * rough)), rough) * strength * once + around * more;
    body += color * (1. - once - more) * around;
    let cab = split(nv, coat_rough);
    top += reflected(normalize(mix(r, n, coat_rough * coat_rough)), coat_rough) * strength * (.04 * cab.x + cab.y);

    var glow = s.glow.rgb;
    if (kind == CLOTH) {
        glow = vec3(0.);
    } else if (kind == SCREEN) {
        glow *= screen(s.here.xy, soft * 12. / .54);
    }
    body += glow;
    let fc = .04 + .96 * exp2((-5.55473 * nv - 6.98316) * nv);
    var c = body * (1. - coat * fc) + top * coat;
    if (kind == WATER) {
        c = mirrored(c, s.at, -v, slope, foam);
    }
    let far = smoothstep(world.right.w, world.up.w, dot(s.at - world.eye.xyz, cross(world.up.xyz, world.right.xyz)));
    c = mix(c, world.haze.rgb, far);
    return vec4(c, s.color.a);
}

// Whole pictures.

struct Show {
    mid: vec2<f32>,
    mixed: f32,
    exposure: f32,
    vignette: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
};

@group(0) @binding(0) var<uniform> show: Show;
@group(0) @binding(1) var fast: texture_2d<f32>;
@group(0) @binding(2) var fine: texture_2d<f32>;
@group(0) @binding(3) var linear_: sampler;

struct Quad {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn whole(@builtin(vertex_index) i: u32) -> Quad {
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return Quad(vec4(uv.x * 2. - 1., 1. - uv.y * 2., 0., 1.), uv);
}

/// One of the soft samples, added to the ones before by the blend.
@fragment
fn stack(q: Quad) -> @location(0) vec4<f32> {
    return vec4(min(textureSampleLevel(fine, linear_, q.uv, 0.).rgb, vec3(24.)), 1.);
}

/// Khronos PBR neutral: it keeps the blues blue.
fn tone(from_: vec3<f32>) -> vec3<f32> {
    let s = .76;
    let x = min(from_.r, min(from_.g, from_.b));
    let c = from_ - select(.04, x - 6.25 * x * x, x < .08);
    let p = max(c.r, max(c.g, c.b));
    if (p < s) { return c; }
    let e = 1. - s;
    let n = 1. - e * e / (p + e - s);
    return mix(c * n / p, vec3(n), 1. - 1. / (.15 * (p - n) + 1.));
}

/// The finished picture, in the byte order GPUI takes (blue first).
@fragment
fn finish(q: Quad) -> @location(0) vec4<f32> {
    var c = mix(textureSampleLevel(fast, linear_, q.uv, 0.).rgb, textureSampleLevel(fine, linear_, q.uv, 0.).rgb, show.mixed);
    c *= show.exposure * (1. - show.vignette * smoothstep(.25, 1.1, length((q.uv - show.mid) * vec2(1.25, 1.))));
    c = tone(c);
    c = select(1.055 * pow(max(c, vec3(0.)), vec3(1. / 2.4)) - .055, c * 12.92, c <= vec3(.0031308));
    let noise = fract(sin(dot(q.clip.xy, vec2(12.9898, 78.233))) * 43758.5453) - .5;
    return vec4(c + noise / 220., 1.).bgra;
}
