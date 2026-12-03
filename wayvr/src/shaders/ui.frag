#version 310 es
precision highp float;

// Draws a frame of the UI. The texture holds sRGB-encoded color that is
// premultiplied by alpha; the output is linear color with straight alpha,
// which is what an OpenVR overlay texture is expected to hold.

layout (location = 0) in vec2 in_uv;
layout (location = 0) out vec4 out_color;

layout (set = 0, binding = 0) uniform sampler2D in_texture;

void main()
{
    vec4 c = texture(in_texture, in_uv);
    vec3 rgb = c.a > 0.0 ? min(c.rgb / c.a, vec3(1.0)) : vec3(0.0);

    bvec3 cutoff = lessThan(rgb, vec3(0.04045));
    vec3 higher = pow((rgb + vec3(0.055)) / vec3(1.055), vec3(2.4));
    vec3 lower = rgb / vec3(12.92);

    out_color = vec4(mix(higher, lower, cutoff), c.a);
}
