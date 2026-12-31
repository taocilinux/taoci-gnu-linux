//! The shaders, once for desktop GL and for GLES 3. `DESKTOP` or `EMBEDDED`
//! goes in front of each.

pub const DESKTOP: &str = "#version 330 core\n";
pub const EMBEDDED: &str = "#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;
";

pub const VERT: &str = "uniform vec4 rect; // x, y, w, h in target pixels, y down
uniform vec2 size;
out vec2 uv;
void main() {
    uv = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    vec2 p = (rect.xy + uv * rect.zw) / size;
    gl_Position = vec4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
}";

/// A surface as 32 rows that can each have their own place, see `shape`. `past`
/// is where they were when the shutter opened. The mesh grows by how far it
/// moved, so the smear has room outside the surface.
pub const ROWS_VERT: &str = "uniform vec4 rows[33]; // left, right, y
uniform vec4 past[33];
uniform vec2 size;
uniform mat3 turn; // for a turned or flipped target
out vec2 uv;
out vec2 spot; // in target pixels, y down
out vec2 smear; // how far the surface moved, in its own size
out vec2 span; // width of this row and height of it all, in pixels
void main() {
    int i = gl_VertexID >> 1;
    float side = float(gl_VertexID & 1);
    vec4 row = rows[i];
    vec4 old = past[i];
    vec2 p = vec2(mix(row.x, row.y, side), row.z);
    vec2 moved = p - vec2(mix(old.x, old.y, side), old.z);
    int a = max(i - 1, 0);
    int b = min(i + 1, 32);
    float wide = max(row.y - row.x, 1.0);
    float high = max((rows[b].z - rows[a].z) / float(b - a) * 32.0, 1.0);
    smear = clamp(moved / vec2(wide, high), -0.5, 0.5);
    span = vec2(row.y - row.x, rows[32].z - rows[0].z);
    uv = vec2(side, float(i) / 32.0);
    vec2 room = abs(smear) * 0.5;
    vec2 more = vec2(side * 2.0 - 1.0, i == 0 ? -1.0 : i == 32 ? 1.0 : 0.0) * room;
    uv += more;
    spot = p + more * vec2(wide, high);
    p = spot / size;
    vec3 at = turn * vec3(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 1.0);
    gl_Position = vec4(at.xy, 0.0, 1.0);
}";

/// `rise` brings the content in row by row over a steady background, and `stretch`
/// makes what is in a column taller.
///
/// `glass` > 0 puts the blurred scene behind the surface and thins its dark
/// fill. Text and icons are light, so they keep their full opacity.
pub const QUAD: &str = "uniform sampler2D tex;
uniform sampler2D behind;
uniform vec2 size;
uniform float opacity;
uniform float glass;
uniform int flip;
uniform float rise[10];
uniform float travel;
uniform vec4 stretch[4]; // middle, half width, how much
// Left and right edge, an empty column, and 1 for only what differs from that
// column, 2 for only what is much lighter. For a whole surface the third is the
// column that `rise` comes in over, if it has another than 0.985.
uniform vec4 part;
uniform vec4 knob; // middle, half width, how far it is pushed in
uniform float hold; // 1 takes the glass from the bottom row alone
uniform vec4 sink; // from, to, and how much it takes on the icon's colour
uniform float edge; // light line: 1 along the top, 2 all round, 3 not below
in vec2 uv;
in vec2 smear;
in vec2 span;
in vec2 spot;
out vec4 color;
vec4 tap(vec2 at) {
    return texture(tex, flip == 1 ? vec2(at.x, 1.0 - at.y) : at);
}
// How much of this is the piece itself and not the empty taskbar.
float own(vec4 c, float y) {
    vec4 off = abs(c - texture(tex, vec2(part.z, y)));
    float d = max(off.r, max(off.g, off.b));
    return part.w > 1.5 ? smoothstep(0.1, 0.4, d) * step(y, 0.9) : smoothstep(0.004, 0.03, d);
}
// What passed this point while the shutter was open, and for how much of it.
float covered = 1.0;
vec4 passed(vec2 at, vec2 way) {
    vec2 px = way * vec2(textureSize(tex, 0));
    int n = int(clamp(length(px) / 2.0, 1.0, 24.0));
    // A different start for each pixel hides the steps.
    float grain = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
    vec4 sum = vec4(0.0);
    float all = 0.0;
    for (int i = 0; i < n; i++) {
        vec2 p = at + way * ((float(i) + grain) / float(n) - 0.5);
        vec2 in_it = step(vec2(0.0), p) * step(p, vec2(1.0));
        sum += tap(p) * in_it.x * in_it.y;
        all += in_it.x * in_it.y;
    }
    covered = all / float(n);
    return sum / max(all, 1.0);
}
void main() {
    vec2 at = vec2(mix(part.x, part.y, uv.x), uv.y);
    float px = at.x;
    for (int i = 0; i < 4; i++) {
        // Taller and a little thinner. The line under a button stays put.
        if (abs(px - stretch[i].x) < stretch[i].y && uv.y < 0.9) {
            at.x = stretch[i].x + (px - stretch[i].x) / (1.0 - 0.4 * stretch[i].z);
            at.y = 0.5 + (uv.y - 0.5) / (1.0 + stretch[i].z);
        }
    }
    if (knob.w != 0.0) {
        vec2 ts = vec2(textureSize(tex, 0));
        vec2 reach = vec2(knob.z, knob.z * ts.x / ts.y);
        vec2 d = at - knob.xy;
        if (all(lessThan(abs(d), reach))) {
            d /= 1.0 - knob.w;
            // Beside the button is the plain title bar.
            at = all(lessThan(abs(d), reach)) ? knob.xy + d : vec2(knob.x - reach.x - 1.0 / ts.x, at.y);
        }
    }
    float row = clamp(uv.y, 0.0, 1.0) * 9.0;
    int low = min(int(row), 8);
    float come = mix(rise[low], rise[low + 1], row - float(low));
    at.y -= (1.0 - come) * travel;
    vec2 far = abs(smear) * vec2(textureSize(tex, 0));
    bool fast = max(far.x, far.y) > 1.0 && part.w < 0.5;
    vec4 c = fast ? passed(at, smear) : tap(clamp(at, 0.0, 1.0));
    if (come < 0.999) {
        vec4 empty = tap(vec2(part.z > 0.0 ? part.z : 0.985, uv.y));
        // The surface has room for a shadow around it. Nothing is filled there.
        empty *= min(1.0, tap(uv).a / max(empty.a, 0.001));
        // Content on its way up leaves its own edge open.
        c += empty * max(0.0, 1.0 - c.a / max(empty.a, 0.001));
        c = mix(empty, c, clamp(come, 0.0, 1.0));
    }
    float only = covered;
    if (part.w > 0.5) {
        only = own(c, at.y);
        vec2 px = smear * vec2((part.y - part.x) * float(textureSize(tex, 0).x), textureSize(tex, 0).y);
        if (length(px) > 1.0) {
            // The same as above, but for one piece of the taskbar.
            int n = int(clamp(length(px), 4.0, 24.0));
            vec4 sum = vec4(0.0);
            float all = 0.0;
            for (int i = 0; i < n; i++) {
                vec2 p = uv + smear * ((float(i) + 0.5) / float(n) - 0.5);
                vec2 in_it = step(vec2(0.0), p) * step(p, vec2(1.0));
                p = clamp(p, 0.0, 1.0);
                vec4 one = tap(vec2(mix(part.x, part.y, p.x), p.y));
                float much = own(one, p.y) * in_it.x * in_it.y;
                sum += one * much;
                all += much;
            }
            c = all > 0.0 ? sum / all : c;
            only = all / float(n);
        }
    }
    if (glass > 0.0) {
        float light = max(c.r, max(c.g, c.b));
        float keep = mix(1.0, mix(0.62, 1.0, smoothstep(0.12, 0.45, light)), glass);
        vec2 here = vec2(gl_FragCoord.x, mix(gl_FragCoord.y, 0.5, hold));
        vec3 back = texture(behind, here / size).rgb;
        // Dark clay over a blur turns grey without this.
        back = clamp(mix(vec3(dot(back, vec3(0.2126, 0.7152, 0.0722))), back, 1.7), 0.0, 1.0);
        float mask = smoothstep(0.0, 0.5, c.a);
        c *= keep;
        c = vec4(c.rgb + back * mask * (1.0 - c.a), max(c.a, mask));
    }
    if (edge > 0.5) {
        vec2 px = min(uv, 1.0 - uv) * span;
        float line = edge > 1.5 ? min(px.x, edge > 2.5 ? uv.y * span.y : px.y) : uv.y * span.y;
        float lit = mix(0.34, 0.09, uv.y) * (1.0 - step(1.0, line)) * c.a;
        // A thin line is lost in the blur of a fast surface.
        lit *= step(0.0, line) / (1.0 + max(far.x, far.y));
        c.rgb += (vec3(1.0, 0.95, 0.87) - c.rgb) * lit;
    }
    if (sink.y > 0.0) {
        // Gone by the time it is behind the middle of the icon.
        only *= 1.0 - smoothstep(sink.x, sink.y, spot.y);
        c.rgb = mix(c.rgb, vec3(0.94, 0.92, 0.88) * c.a, sink.z);
    }
    color = c * opacity * only;
}";

/// A soft shadow of a bent surface, drawn on rows grown by `reach`.
pub const SHADE: &str = "uniform float reach;
uniform float opacity;
in vec2 uv;
in vec2 span;
out vec4 color;
float side(float d) { return smoothstep(0.0, 2.0 * reach, d); }
void main() {
    vec2 a = uv * span;
    vec2 b = span - a;
    float s = side(a.x) * side(b.x) * side(a.y) * side(b.y);
    color = vec4(vec3(0.045, 0.032, 0.022), 1.0) * s * opacity;
}";

pub const DOWN: &str = "uniform sampler2D tex;
uniform vec2 texel; // of the source
in vec2 uv;
out vec4 color;
void main() {
    vec2 p = vec2(uv.x, 1.0 - uv.y);
    vec4 s = texture(tex, p) * 4.0;
    s += texture(tex, p + texel * vec2(1, 1)) + texture(tex, p + texel * vec2(-1, 1));
    s += texture(tex, p + texel * vec2(1, -1)) + texture(tex, p + texel * vec2(-1, -1));
    color = s / 8.0;
}";

pub const UP: &str = "uniform sampler2D tex;
uniform vec2 texel;
in vec2 uv;
out vec4 color;
void main() {
    vec2 p = vec2(uv.x, 1.0 - uv.y);
    vec2 h = texel * 0.5;
    vec4 s = texture(tex, p + vec2(-h.x * 2.0, 0)) + texture(tex, p + vec2(h.x * 2.0, 0));
    s += texture(tex, p + vec2(0, h.y * 2.0)) + texture(tex, p + vec2(0, -h.y * 2.0));
    s += 2.0 * (texture(tex, p + h) + texture(tex, p - h));
    s += 2.0 * (texture(tex, p + vec2(h.x, -h.y)) + texture(tex, p + vec2(-h.x, h.y)));
    color = s / 12.0;
}";
