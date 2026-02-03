const PI: f32       = 3.14159265358979;
const TWO_PI: f32   = 6.28318530717959;
const GOLDEN_RATIO: f32 = 1.6180339887;
const NUM_POINTS: u32   = 10000u;
const NUM_BANDS:  u32   = 32u;
const SPIKE_LAYERS: u32 = 6u;

struct Params {
    t:     f32,
    w:     f32,
    h:     f32,
    audio: f32,
    bands: array<vec4<f32>, 8>,
}
@group(0) @binding(0) var<uniform> p: Params;

struct VertexOutput {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) is_bg: u32,
    @location(2) @interpolate(flat) band_idx: u32,
    @location(3) @interpolate(flat) band_val: f32,
    @location(4) @interpolate(flat) layer: u32,
    @location(5) @interpolate(flat) spike_dist: f32,
};

fn fib_sphere_dir(i: u32, n: u32) -> vec3<f32> {
    let fi = f32(i);
    let fn_ = f32(n);
    let theta = acos(1.0 - 2.0 * fi / (fn_ - 1.0));
    let phi = TWO_PI * fi / GOLDEN_RATIO;
    return vec3(sin(theta) * cos(phi), cos(theta), sin(theta) * sin(phi));
}

fn get_band(idx: u32) -> f32 {
    return p.bands[idx / 4u][idx % 4u];
}

fn rot_y(angle: f32) -> mat3x3<f32> {
    let c = cos(angle); let s = sin(angle);
    return mat3x3<f32>(vec3(c, 0.0, s), vec3(0.0, 1.0, 0.0), vec3(-s, 0.0, c));
}

fn rot_all(t: f32) -> mat3x3<f32> {
    let a = t * 0.2;
    let b = t * 0.3;
    let c = t * 0.15;

    let ca = cos(a); let sa = sin(a);
    let cb = cos(b); let sb = sin(b);
    let cc = cos(c); let sc = sin(c);

    return mat3x3<f32>(
        vec3(cb*cc, -cb*sc, sb),
        vec3(sa*sb*cc + ca*sc, -sa*sb*sc + ca*cc, -sa*cb),
        vec3(-ca*sb*cc + sa*sc, ca*sb*sc + sa*cc, ca*cb)
    );
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VertexOutput {
    var out: VertexOutput;

    if (ii == 0u) {
        let x = select(1.0, -1.0, vi == 0u || vi == 2u);
        let y = select(1.0, -1.0, vi == 0u || vi == 1u);
        out.pos = vec4(x, y, 0.0, 1.0);
        out.is_bg = 1u;
        return out;
    }

    let pt_idx = ii - 1u;
    let dir = fib_sphere_dir(pt_idx, 10000u);

    var best_dot: f32 = -1.0;
    var best_band: u32 = 0u;
    for (var b: u32 = 0u; b < NUM_BANDS; b++) {
        let bd = fib_sphere_dir(b, NUM_BANDS);
        let d = dot(dir, bd);
        if (d > best_dot) {
            best_dot = d;
            best_band = b;
        }
    }
    
    let y_val = get_band(best_band);
    let x_dist = 1.0 - best_dot;

    let k = 100.0;
    let spike_influence = (y_val * y_val) / (1.0 + (k / (y_val + 0.001)) * pow(x_dist, 1.2));
    
    let base_radius = 180.0;
    let max_height = 200.0;

    let radius = (base_radius + (spike_influence * max_height)) * (1.0 + p.audio);

    let angle = p.t;
    let world = rot_all(angle) * dir * radius;
    let cam_z = 600.0;
    let scale = cam_z / (cam_z + world.z);
    
    let size = 1.8 * scale * (0.4 + y_val * 0.6) * 1.5;

    let u = select(1.0, -1.0, vi == 0u || vi == 2u);
    let v = select(1.0, -1.0, vi == 0u || vi == 1u);

    out.pos = vec4(
        ((p.w*0.5 + world.x * scale + u * size) / p.w) * 2.0 - 1.0,
        1.0 - ((p.h*0.5 - world.y * scale + v * size) / p.h) * 2.0,
        (world.z / cam_z + 1.0) * 0.5,
        1.0
    );
    out.uv = vec2(u, v);
    out.is_bg = 0u;
    out.band_idx = best_band;
    out.band_val = y_val;
    out.spike_dist = x_dist;
    return out;
}

@fragment
fn fs(in: VertexOutput) -> @location(0) vec4<f32> {
    if (in.is_bg == 1u) {
        return vec4(0.000, 0.000, 0.00, 1.0);
    }

    let dist = length(in.uv);
    if (dist > 1.0) { discard; }

    let layer_t = f32(in.layer) / f32(SPIKE_LAYERS - 1u);

    let hue = fract(p.t * 0.5);
    let sat = mix(0.9, 0.1, layer_t * in.band_val); 
    let val = mix(0.4, 0.8, layer_t);

    var color = hsv_to_rgb(vec3(fract(hue), 0.5 + p.audio, val));

    let core_glow = exp(-15.0 * in.spike_dist) * in.band_val; 

    let edge_glow = exp(-3.0 * in.spike_dist) * in.band_val;
    color += vec3(1.0, 0.95, 0.9) * (core_glow + edge_glow);

    let alpha = (1.0 - dist * dist) * mix(0.3, 0.9, in.band_val + core_glow);
    
    return vec4(color, alpha);
}

fn hsv_to_rgb(hsv: vec3<f32>) -> vec3<f32> {
    let h = hsv.x * 6.0;
    let s = hsv.y;
    let v = hsv.z;
    let c = v * s;
    let x = c * (1.0 - abs(fract(h * 0.5) * 2.0 - 1.0));
    let m = v - c;
    var rgb: vec3<f32>;
    if (h < 1.0) { rgb = vec3(c, x, 0.0); }
    else if (h < 2.0) { rgb = vec3(x, c, 0.0); }
    else if (h < 3.0) { rgb = vec3(0.0, c, x); }
    else if (h < 4.0) { rgb = vec3(0.0, x, c); }
    else if (h < 5.0) { rgb = vec3(x, 0.0, c); }
    else { rgb = vec3(c, 0.0, x); }
    return rgb + m;
}