// Rounded rectangles. Each rectangle is two triangles; the fragment shader
// works out the distance to the rounded edge so corners and the soft shadow
// come from the same code.

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) local: vec2<f32>,
    @location(2) half_size: vec2<f32>,
    @location(3) params: vec2<f32>,
}

@vertex
fn vs_main(
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) local: vec2<f32>,
    @location(3) half_size: vec2<f32>,
    @location(4) params: vec2<f32>,
) -> VertexOutput {
    var out: VertexOutput;
    out.position = vec4<f32>(pos, 0.0, 1.0);
    out.color = color;
    out.local = local;
    out.half_size = half_size;
    out.params = params;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let radius = in.params.x;
    let soft = max(in.params.y, 0.5);
    let q = abs(in.local) - (in.half_size - vec2<f32>(radius, radius));
    let d = length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - radius;
    let a = 1.0 - smoothstep(-soft, soft, d);
    return vec4<f32>(in.color.rgb, in.color.a * a);
}
