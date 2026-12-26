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
    sky_color: vec4<f32>,    // w: the most light the beam sends off anything
    rays: vec4<f32>,         // the picture's top left corner one step ahead of the eye, and its width and height there
    around: array<vec4<f32>, 9>,
    top: vec4<f32>,          // the sky; w: stars
    low: vec4<f32>,          // w: how much snow lies
    horizon: vec4<f32>,      // w: how much snow falls
    glow: vec4<f32>,         // where the sun went down; w: how strong
    deep: vec4<f32>,         // the water; w: how many islands
    mid: vec4<f32>,          // w: how many posts
    pale: vec4<f32>,         // w: how many lamps
    foam: vec4<f32>,         // w: how softly the beam's edge starts
    ray_at: vec4<f32>,       // the beam; w: how strong
    ray_to: vec4<f32>,       // which way; w: where its edge is, as a cosine
    sea: vec4<f32>,          // how far into the sway (an angle), pan, how far ice reaches, the beam's inner edge
    isles: array<vec4<f32>, 12>,  // x, z, radius, how flat
    posts: array<vec4<f32>, 12>,  // x, how tall, z, half as wide as it is
    paints: array<vec4<f32>, 12>,
    lamps: array<vec4<f32>, 24>,  // x, y, z, how bright
    stuff: array<vec4<f32>, 23>,  // color; w: how much of a metal
    skins: array<vec4<f32>, 23>,  // rough, coat, coat rough
};

@group(0) @binding(0) var<uniform> world: World;
@group(1) @binding(0) var sun_map: texture_depth_2d;
@group(1) @binding(1) var sky_map: texture_depth_2d;
@group(1) @binding(2) var compare: sampler_comparison;
@group(1) @binding(3) var room: texture_2d<f32>;
@group(1) @binding(4) var smooth_: sampler;

struct Part {
    @location(0) pos: vec3<f32>,
    @location(1) nor: vec4<f32>,    // w: what it's made of
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) color: vec4<f32>,
    @location(6) skin: vec4<f32>,   // rough, coat, coat rough, kind
    @location(7) glow: vec4<f32>,   // w: how much of a metal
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
const STUFF = 1.;    // made of what its corners say, and snow lies on it
const BEAM = 3.;
const HALO = 4.;
const WATER = 5.;
const CLOTH = 6.;
const POOL = 7.;
const FLAKE = 8.;
const WAKE = 9.;
const SNOW = 22;
const LONG = 1.62;   // a flag

struct Fold {
    at: vec2<f32>,
    out: vec2<f32>,
};

/// How far the open part of a flag swings out at `x`.
fn wave(x: f32, amp: f32, i: f32) -> f32 {
    let t = world.sea.x;
    return amp * (sin(x * 3.6 - t * 2. - i * 1.3) * min(1., x * 1.4) + sin(x * 6.4 - t * 3. - i) * .28 * min(1., x));
}

/// Where the cloth is, seen from above, `s` along it. What isn't open yet is still rolled up at the end.
fn fold(s: f32, open: f32, speed: f32, i: f32) -> Fold {
    let l = LONG * clamp(open, 0., 1.);
    let amp = (.05 + .06 * open + min(.06, abs(speed) * .03)) * min(1., l * 1.2);
    if (s <= l) {
        let d = (wave(s + .01, amp, i) - wave(s - .01, amp, i)) / .02;
        return Fold(vec2(s, wave(s, amp, i)), normalize(vec2(-d, 1.)));
    }
    let slope = (wave(l + .01, amp, i) - wave(max(0., l - .01), amp, i)) / .02;
    let base = atan(slope) * min(1., l * 3.);
    let c = cos(base);
    let d = sin(base);
    let th = (s - l) / .078;
    let r = .078 * (1. - .035 * th);
    let a = sin(th) * r;
    let b = .078 - cos(th) * r;
    let n = vec2(-sin(th), cos(th));
    return Fold(vec2(l + a * c - b * d, wave(l, amp, i) + a * d + b * c), vec2(n.x * c - n.y * d, n.x * d + n.y * c));
}

struct Spot {
    at: vec3<f32>,
    nor: vec3<f32>,
};

/// A corner of the part, before it's put in its place.
fn local(p: Part) -> Spot {
    if (p.skin.w == CLOTH) {
        let open = p.color.x;
        let f = fold(p.pos.x, open, p.color.y, p.color.z);
        let sag = .16 * (1. - min(1., open)) * min(1., open * 3.) + .035 * open;
        let x = min(f.at.x, LONG * clamp(open, 0., 1.));
        let at = vec3(.035 + f.at.x + f.out.x * p.pos.z, p.pos.y - sag * x * x / LONG, f.at.y + f.out.y * p.pos.z);
        return Spot(at, vec3(f.out.x, 0., f.out.y) * select(1., -1., p.pos.z < 0.));
    }
    if (i32(round(p.nor.w * 127.)) == SNOW) {
        // Under what it lies on, and gone when there's none.
        let snow = world.low.w;
        return Spot(vec3(p.pos.x, p.pos.y - (1. - snow) * .1, p.pos.z) * step(.01, snow), p.nor.xyz);
    }
    return Spot(p.pos, p.nor.xyz);
}

fn placed(p: Part, at: vec3<f32>) -> vec3<f32> {
    let q = vec4(at, 1.);
    return vec3(dot(p.m0, q), dot(p.m1, q), dot(p.m2, q));
}

@vertex
fn part(p: Part) -> Seen {
    var o: Seen;
    let l = local(p);
    let n = l.nor;
    o.at = placed(p, l.at);
    o.here = l.at;
    o.color = p.color;
    o.skin = p.skin;
    o.glow = p.glow;
    if (p.skin.w == HALO) {
        let mid = vec3(p.m0.w, p.m1.w, p.m2.w);
        let size = length(vec3(p.m0.x, p.m1.x, p.m2.x));
        o.at = mid + (world.right.xyz * p.pos.x + world.up.xyz * p.pos.y) * size;
    } else if (p.skin.w == FLAKE) {
        // Every flake falls a whole number of half boxes in one sway, and has a twin half a box above it.
        let size = p.nor.w * 5.;
        let t = world.sea.x;
        let y = p.pos.y - t / (2. * PI) * 4.5 * select(1., 2., size > 1.2);
        let a = t + p.nor.z * 2. * PI;
        let q = vec3(p.pos.x + sin(a) * .16 * min(size, 1.6), y - floor(y / 9.) * 9. - .2, p.pos.z + cos(a) * .1);
        let far = max(dot(q - world.eye.xyz, cross(world.up.xyz, world.right.xyz)), .1);
        let r = clamp(.0147 * size, far * .0005, far * .006);
        o.at = q + (world.right.xyz * p.nor.x + world.up.xyz * p.nor.y) * r;
        o.here = vec3(p.nor.xy, size);
        o.color.a = world.horizon.w * smoothstep(-.2, .4, q.y) * select(1., .5, size > 2.5) * .85;
    } else if (p.skin.w == CLOTH) {
        o.color = vec4(p.nor.xyz * p.nor.xyz, 1.);
        o.glow = vec4(o.color.rgb * vec3(1., .74, .42) * p.glow.x, 0.);
    } else {
        let m = i32(round(p.nor.w * 127.));
        if (m > 0) {
            o.color = vec4(world.stuff[m].rgb, 1.);
            o.skin = vec4(world.skins[m].rgb, STUFF);
            o.glow = vec4(0., 0., 0., world.stuff[m].w);
        }
    }
    // The normal of a stretched part: the cross products of its axes.
    let x = vec3(p.m0.x, p.m1.x, p.m2.x);
    let y = vec3(p.m0.y, p.m1.y, p.m2.y);
    let z = vec3(p.m0.z, p.m1.z, p.m2.z);
    o.nor = cross(y, z) * n.x + cross(z, x) * n.y + cross(x, y) * n.z;
    o.clip = world.proj_view * vec4(o.at, 1.);
    return o;
}

@vertex
fn shadow(p: Part) -> @builtin(position) vec4<f32> {
    return world.proj_view * vec4(placed(p, local(p).at), 1.);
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

fn shine(l: vec3<f32>, v: vec3<f32>, n: vec3<f32>, rough: f32, base: vec3<f32>) -> vec3<f32> {
    let a = rough * rough;
    let a2 = a * a;
    let h = normalize(l + v);
    let nl = clamp(dot(n, l), 0., 1.);
    let nv = clamp(dot(n, v), 0., 1.);
    let nh = clamp(dot(n, h), 0., 1.);
    let vh = clamp(dot(v, h), 0., 1.);
    let d = nh * nh * (a2 - 1.) + 1.;
    let vis = .5 / max(nl * sqrt(a2 + (1. - a2) * nv * nv) + nv * sqrt(a2 + (1. - a2) * nl * nl), 1e-6);
    let f = base + (1. - base) * exp2((-5.55473 * vh - 6.98316) * vh);
    return f * vis * a2 / (PI * d * d);
}

/// How much of the room a coat reflects: scale and bias.
fn split(nv: f32, rough: f32) -> vec2<f32> {
    let r = rough * vec4(-1., -.0275, -.572, .022) + vec4(1., .0425, 1.04, -.04);
    let a = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
    return vec2(-1.04, 1.04) * a + r.zw;
}

/// The slope of the water: five swells that cross, slower ones first.
fn swell(p: vec2<f32>) -> vec2<f32> {
    let t = world.sea.x;
    let far = 1. / (1. + .006 * dot(p, p));
    return vec2(.94, .34) * .020 * cos(dot(p, vec2(.94, .34)) * 1.3 + t)
        + vec2(-.50, .87) * .017 * cos(dot(p, vec2(-.50, .87)) * 2.1 + t + 1.7)
        + vec2(.24, -.97) * .014 * cos(dot(p, vec2(.24, -.97)) * 3.7 - t * 2. + .6) * far
        + vec2(.77, .64) * .012 * cos(dot(p, vec2(.77, .64)) * 6.1 + t * 2. + 4.1) * far
        + vec2(-.83, .55) * .012 * cos(dot(p, vec2(-.83, .55)) * 11.3 - t * 3. + 2.2) * far * far;
}

/// How far it is to the closest island.
fn shore(p: vec2<f32>) -> f32 {
    var d = 99.;
    for (var i = 0; i < i32(world.deep.w); i++) {
        let isle = world.isles[i];
        d = min(d, (length((p - isle.xy) / vec2(1., isle.w)) - isle.z) * mix(1., isle.w, .5));
    }
    return d;
}

fn scatter(p: vec2<f32>) -> vec2<f32> {
    return fract(sin(vec2(dot(p, vec2(127.1, 311.7)), dot(p, vec2(269.5, 183.3)))) * 43758.5453);
}

/// Broken ice: how far it is to the middle of a piece, and to its edge.
fn floe(p: vec2<f32>) -> vec2<f32> {
    let i = floor(p);
    let f = fract(p);
    var a = 9.;
    var b = 9.;
    for (var y = -1; y < 2; y++) {
        for (var x = -1; x < 2; x++) {
            let g = vec2(f32(x), f32(y));
            let d = length(g + scatter(i + g) * .8 - f);
            if (d < a) { b = a; a = d; } else { b = min(b, d); }
        }
    }
    return vec2(a, b - a);
}

struct Water {
    color: vec3<f32>,
    foam: f32,
    ice: f32,
};

fn water(p: vec2<f32>, slope: vec2<f32>, px: f32) -> Water {
    let t = world.sea.x;
    let d = shore(p);
    var c = mix(world.mid.rgb, world.deep.rgb, smoothstep(.5, 11., d)) * (1. + dot(slope, vec2(.6, .8)) * 2.4);
    c = mix(c, world.pale.rgb, .7 * exp(-max(d, 0.) * 2.1));
    let aa = px + .012;
    let wob = .022 * sin(p.x * 5.1 + p.y * 3.3 + t) + .016 * sin(p.x * 9.7 - p.y * 7.9 - t);
    let breath = .03 * sin(t);
    let line = 1. - smoothstep(.07 - aa, .07 + aa, d + wob - breath);
    let o = d + wob * 1.8 + breath;
    let outer = (smoothstep(.22 - aa, .22 + aa, o) - smoothstep(.24 - aa, .24 + aa, o))
        * (.5 + .5 * sin(p.x * 2.3 + p.y * 1.7));
    var foam = clamp(line + outer * .5, 0., 1.);
    var ice = 0.;
    let snow = world.low.w;
    if (snow > .01 && d < 2.) {
        let f = floe(p * 2.1 + vec2(.08 * sin(t + d), 0.));
        let reach = min(world.sea.z, 1.35 - f.x * .9 + .35 * sin(p.x * 1.9 + p.y)) - .06;
        ice = snow * smoothstep(.05, .05 + aa * 2., f.y)
            * (1. - smoothstep(reach - .06, reach + .06, d + (1. - snow) * 1.5));
        foam *= 1. - .6 * snow;
    }
    return Water(mix(mix(c, world.foam.rgb, foam), vec3(.80, .88, .95), ice * .82), foam, ice);
}

/// The buildings and the lamps in the water. `lit` is the light that falls on it.
fn mirrored(under: vec3<f32>, at: vec3<f32>, eye: vec3<f32>, slope: vec2<f32>, foam: f32, lit: vec3<f32>) -> vec3<f32> {
    var c = under;
    let ray = reflect(eye, normalize(vec3(-slope.x * 1.7, 1., -slope.y * 1.7)));
    let glance = .10 + .62 * pow(1. - clamp(-eye.y, 0., 1.), 3.);
    let flat_ = max(length(ray.xz), .001);
    let dir = ray.xz / flat_;
    let rise = ray.y / flat_;
    let pan = vec2(world.sea.y, 0.);
    let edge = shore(at.xz - pan);
    for (var i = 0; i < i32(world.mid.w); i++) {
        let t = world.posts[i];
        if (t.y < .05) { continue; }
        let to = t.xz + pan - at.xz;
        let along = dot(to, dir);
        let away = abs(dot(to, vec2(-dir.y, dir.x)));
        let h = along * rise;
        let soft = .12 + .05 * max(along, 0.);
        let hit = (1. - smoothstep(t.w - soft, t.w + soft, away)) * step(0., along) * smoothstep(-.1, .3, h)
            * (1. - smoothstep(t.y * .55, t.y, h)) * (1. - foam) * smoothstep(0., .4, edge);
        c = mix(c, world.paints[i].rgb * lit, hit * glance * .5);
    }
    for (var i = 0; i < i32(world.pale.w); i++) {
        let l = world.lamps[i];
        if (l.w < .01) { continue; }
        let to = l.xz + pan - at.xz;
        let along = dot(to, dir);
        let away = dot(to, vec2(-dir.y, dir.x));
        let h = along * rise - l.y;
        let wide = .05 + .035 * max(along, 0.);
        let tall = .3 + .5 * l.y;
        let streak = step(0., along) * exp(-away * away / (wide * wide)) * exp(-h * h / (tall * tall));
        let pool = .10 * exp(-dot(to, to) / 1.6);
        c += vec3(1., .521, .168) * l.w * (streak * (glance + .12) * 1.5 + pool) * (1. - foam * .6);
    }
    return c;
}

/// The foam behind a ship: two lines that spread, and a strip between them. `p` is 0 to 1 from the far end to the bow, and
/// how far to the side in half widths.
fn trail(p: vec2<f32>) -> f32 {
    let t = clamp((250. - p.x * 256.) / 240., 0., 1.);
    let q = (abs(p.y) * 64. - 7. - 46. * t) / (1.4 + 5. * t);
    let line = 1. - pow(1. - .75 * pow(1. - t, 1.6), 3.6 * sqrt(max(1. - q * q, 0.)));
    let strip = .53 * clamp((p.x * 256. - 60.) / 190., 0., 1.) * (1. - smoothstep(7., 9., abs(p.y) * 64.));
    return (1. - (1. - line) * (1. - strip)) * step(p.x * 256., 253.);
}

/// How far inside the big beam a place is, from the way to the lamp: 0 at the edge, 1 in the middle.
fn inside(l: vec3<f32>) -> f32 {
    return pow(smoothstep(world.ray_to.w, world.sea.w, dot(-l, world.ray_to.xyz)), world.foam.w);
}

/// Its light levels off below `sky_color.w`, so what's in it can still be seen.
fn dimmed(c: vec3<f32>) -> vec3<f32> {
    return c / (1. + max(c.r, max(c.g, c.b)) / world.sky_color.w);
}

/// The big beam where it's strongest: which way it comes from, and how strong.
fn beamed(at: vec3<f32>) -> vec4<f32> {
    let to = world.ray_at.xyz - at;
    let d = length(to);
    let l = to / max(d, 1e-4);
    let fade = clamp(1. - pow(d / 26., 4.), 0., 1.);
    let power = world.ray_at.w * pow(max(d, .01), -.35) * fade * fade;
    return vec4(l, power);
}

@fragment
fn paint(s: Seen, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let kind = s.skin.w;
    let raw = normalize(s.nor);
    let dn = max(abs(dpdx(raw)), abs(dpdy(raw)));
    let px = fwidth(shore(s.at.xz - vec2(world.sea.y, 0.)));
    let v = normalize(world.eye.xyz - s.at);
    if (kind == HALO || kind == POOL) {
        let r = select(length(s.here.xy), length(s.here.xz), kind == POOL) * 2.;
        let k = select(vec2(.42, .08), vec2(.5, .12), kind == POOL);
        let a = select(select(mix(k.y, 0., (r - .6) / .4), mix(k.x, k.y, (r - .25) / .35), r < .6), mix(1., k.x, r / .25), r < .25);
        return vec4(s.color.rgb, max(a, 0.) * s.color.a);
    }
    if (kind == FLAKE) {
        let soft_ = select(.35, 0., s.here.z > 1.2);
        return vec4(vec3(1.), (1. - smoothstep(soft_, 1., length(s.here.xy))) * s.color.a);
    }
    if (kind == WAKE) {
        let away = dot(s.at - world.eye.xyz, cross(world.up.xyz, world.right.xyz));
        let c = mix(vec3(1.), world.horizon.rgb, smoothstep(world.right.w, world.up.w, away));
        return vec4(c, trail(vec2((s.here.x + 1.05) / 3.4 + .5, s.here.z / .75)) * s.color.a);
    }
    if (kind == BEAM) {
        // The side toward the eye only, so the cone counts once. Its edges fade to nothing.
        if (!front) { return vec4(0.); }
        let t = clamp((s.here.x - .1) / 9., 0., 1.);
        let a = pow(abs(dot(raw, v)), 1.7) * pow(max(1. - t, 0.), 1.5) * smoothstep(0., .03, t);
        return vec4(mix(vec3(1., .78, .46), vec3(1., .93, .8), smoothstep(0., .35, t)), a * s.color.a);
    }
    var n = select(-raw, raw, front);
    var color = s.color.rgb;
    var slope = vec2(0.);
    var foam = 0.;
    var strength = 1.;
    var metal = s.glow.w;
    var dull = s.skin.x;
    if (kind == WATER) {
        let p = s.at.xz - vec2(world.sea.y, 0.);
        slope = swell(p);
        let w = water(p, slope, px);
        color = w.color;
        foam = w.foam;
        slope *= 1. - .85 * w.ice;
        dull = mix(dull, .7, w.ice);
        n = normalize(vec3(-slope.x, 1., -slope.y));
        strength = .9;
    } else if (kind == STUFF || kind == CLOTH) {
        // Snow lies on whatever faces up.
        let ragged = .07 * sin(s.at.x * 9. + s.at.z * 7.) + .05 * sin(s.at.x * 23. - s.at.z * 19.);
        let lies = world.low.w * smoothstep(.42, .62, n.y + ragged) * smoothstep(.06, .2, s.at.y);
        color = mix(color, vec3(.93, .955, 1.), lies);
        dull = mix(dull, .95, lies);
        metal *= 1. - lies;
    }
    let base = mix(vec3(.04), color, metal);
    let matt = color * (1. - metal);
    let bump = max(dn.x, max(dn.y, dn.z));
    let rough = min(max(dull, .0525) + bump, 1.);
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
    let ray = beamed(s.at);
    // Its soft edge comes after the limit, or the bright middle would make it a hard one.
    let part = inside(ray.xyz);
    let beam = vec3(1., .694, .352) * ray.w * clamp(dot(n, ray.xyz), 0., 1.);
    let own = vec3(.04);
    body += sun * (matt / PI + shine(world.sun_dir.xyz, v, n, rough, base));
    body += sky * (matt / PI + shine(world.sky_dir.xyz, v, n, rough, base));
    body += dimmed(beam * (matt / PI + shine(ray.xyz, v, n, rough, base))) * part;
    top += sun * shine(world.sun_dir.xyz, v, n, coat_rough, own) + sky * shine(world.sky_dir.xyz, v, n, coat_rough, own)
        + dimmed(beam * shine(ray.xyz, v, n, coat_rough, own)) * part;

    // The room.
    let ab = split(nv, rough);
    let once = base * ab.x + ab.y;
    let rest = 1. - (ab.x + ab.y);
    let avg = base + (1. - base) * .047619;
    let more = once * avg / (1. - rest * avg) * rest;
    let around = matte(n) * strength;
    body += reflected(normalize(mix(r, n, rough * rough)), rough) * strength * once + around * more;
    body += matt * (1. - max(once.r, max(once.g, once.b)) - max(more.r, max(more.g, more.b))) * around;
    let cab = split(nv, coat_rough);
    top += reflected(normalize(mix(r, n, coat_rough * coat_rough)), coat_rough) * strength * (.04 * cab.x + cab.y);

    // The lamp at a flag's foot reaches its lower half best.
    body += s.glow.rgb * select(1., 1.15 - .75 * smoothstep(-.55, .6, s.here.y), kind == CLOTH);
    let fc = .04 + .96 * exp2((-5.55473 * nv - 6.98316) * nv);
    var c = body * (1. - coat * fc) + top * coat;
    if (kind == WATER) {
        c = mirrored(c, s.at, -v, slope, foam, (sun + sky + beam * part) / PI + around);
    }
    let far = smoothstep(world.right.w, world.up.w, dot(s.at - world.eye.xyz, cross(world.up.xyz, world.right.xyz)));
    c = mix(c, world.horizon.rgb, far);
    return vec4(c, s.color.a);
}

/// The same number for the same two whole ones, in whole numbers: with a sine, chips don't agree with themselves.
fn hash(p: vec2<f32>) -> f32 {
    let i = vec2<u32>(vec2<i32>(p));
    var h = (i.x * 1597334677u) ^ (i.y * 3812015801u);
    h = (h ^ (h >> 16u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    return f32((h ^ (h >> 16u)) >> 8u) / 16777216.;
}

fn cloudy(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let g = fract(p);
    let f = g * g * (3. - 2. * g);
    return mix(mix(hash(i), hash(i + vec2(1., 0.)), f.x), mix(hash(i + vec2(0., 1.)), hash(i + 1.), f.x), f.y);
}

fn clouds(az: f32, y: f32) -> f32 {
    return cloudy(vec2(az * 5., y * 70.)) * .6 + cloudy(vec2(az * 13., y * 150.)) * .4;
}

/// The sky: three colors from the horizon up, a glow where the sun went down, thin clouds that catch it, and stars.
@fragment
fn sky(q: Quad) -> @location(0) vec4<f32> {
    let r = normalize(cross(world.up.xyz, world.right.xyz) + world.right.xyz * (world.rays.x + q.uv.x * world.rays.z)
        + world.up.xyz * (world.rays.y - q.uv.y * world.rays.w));
    let y = max(r.y, 0.);
    var c = mix(world.horizon.rgb, world.low.rgb, smoothstep(0., .055, y));
    c = mix(c, world.top.rgb, smoothstep(.03, .24, y));
    let side = max(dot(normalize(r.xz), normalize(vec2(world.sun_dir.x, -.9))), 0.) * .5 + .5;
    let glowing = world.glow.w;
    c += world.glow.rgb * glowing * .5 * side * exp(-y * 26.);
    let az = atan2(r.x, -r.z);
    var cloud = clouds(az, y);
    // Right behind, where the angle starts over, both ends of it blend into each other.
    let back = smoothstep(2.2, PI, abs(az)) * .5;
    if back > 0. {
        cloud = mix(cloud, clouds(az - sign(az) * 2. * PI, y), back);
    }
    cloud = smoothstep(.56, .82, cloud) * smoothstep(.012, .05, y) * (1. - smoothstep(.1, .24, y));
    c = mix(c, mix(world.low.rgb, world.glow.rgb, .35 + .5 * glowing * side), cloud * .5);
    let s = vec2(az, y) * 90.;
    let i = floor(s);
    let o = fract(s) - .5 - (vec2(hash(i + 7.), hash(i + 3.)) - .5) * .6;
    c += vec3(.9, .94, 1.) * world.top.w * step(.972, hash(i)) * exp(-dot(o, o) * 90.) * smoothstep(.05, .13, y);
    return vec4(c, 1.);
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
