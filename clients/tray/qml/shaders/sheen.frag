// The sheen: a soft diagonal band of light crossing the glass, kept inside its
// rounded corners. `phase` moves it from one corner (0) to the other (1).
// Compiled to sheen.frag.qsb by build.rs (qsb, Qt Shader Tools).
#version 440

layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;

layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    vec2 size;
    float radius;
    float phase;
    vec4 tone;
};

// Distance to a rounded box of half size `b` and corner radius `r`.
float roundedBox(vec2 p, vec2 b, float r)
{
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main()
{
    vec2 p = qt_TexCoord0 * size;
    float d = roundedBox(p - size * 0.5, size * 0.5, radius);
    float inside = 1.0 - smoothstep(-0.75, 0.75, d);
    // Along the diagonal, about 115 degrees like the mockup's gradient.
    float t = (p.x + 0.47 * p.y) / (size.x + 0.47 * size.y);
    float center = mix(1.25, -0.25, phase);
    float band = 1.0 - smoothstep(0.0, 0.1, abs(t - center));
    float a = tone.a * band * inside * qt_Opacity;
    fragColor = vec4(tone.rgb * a, a);
}
