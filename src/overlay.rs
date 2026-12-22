//! GPU-rendered control overlay.
//!
//! The overlay is a transparent `GtkGLArea` placed above the GStreamer video
//! sink. Everything (buttons, icons, countdown ring and digits, recording HUD,
//! flash and busy spinner) is rasterised by a single OpenGL fragment shader
//! using signed distance fields: no Cairo, no GTK widgets, no software
//! compositing in the application.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use std::rc::Rc;
use std::time::Instant;

use glow::HasContext;
use gtk::gdk;
use gtk::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayAction {
    Photo,
    RecordVideo,
    RecordAudio,
}

const VERTEX_SHADER: &str = r#"
void main() {
    vec2 pos = vec2(
        (gl_VertexID == 1) ? 3.0 : -1.0,
        (gl_VertexID == 2) ? 3.0 : -1.0
    );
    gl_Position = vec4(pos, 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER_BODY: &str = r#"
out vec4 out_color;

uniform vec2  u_size;          // logical widget size
uniform float u_scale;         // device scale factor
uniform float u_unit;          // design unit (scales with window)
uniform float u_radius;        // bottom button radius
uniform vec2  u_btn[3];        // bottom button centres
uniform float u_hover[4];
uniform float u_press[4];
uniform int   u_hover_idx;
uniform int   u_pressed_idx;
uniform int   u_enabled;
uniform int   u_rec_mode;      // 0 = idle, 1 = video, 2 = video + audio
uniform int   u_countdown;
uniform float u_countdown_frac;
uniform int   u_countdown_secs;
uniform float u_flash;
uniform float u_rec_secs;
uniform float u_busy;
uniform float u_saved;
uniform float u_time;
uniform int   u_show_fps;
uniform float u_fps;

float sd_box(vec2 p, vec2 b) {
    vec2 q = abs(p) - b;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0);
}

float sd_rbox(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float sd_circle(vec2 p, float r) {
    return length(p) - r;
}

float sd_ring(vec2 p, float r, float t) {
    return abs(length(p) - r) - t;
}

float sd_seg(vec2 p, vec2 a, vec2 b) {
    vec2 pa = p - a;
    vec2 ba = b - a;
    float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h);
}

void paint(inout vec4 acc, float d, vec4 color) {
    float w = max(fwidth(d) * 0.75, 0.0008);
    float cov = 1.0 - smoothstep(-w, w, d);
    float a = cov * color.a;
    acc.rgb = color.rgb * a + acc.rgb * (1.0 - a);
    acc.a = a + acc.a * (1.0 - a);
}

void paint_glow(inout vec4 acc, float d, vec4 color, float blur) {
    float o = max(d, 0.0);
    float a = color.a * exp(-(o * o) / (2.0 * blur * blur));
    acc.rgb = color.rgb * a + acc.rgb * (1.0 - a);
    acc.a = a + acc.a * (1.0 - a);
}

float camera_icon_sdf(vec2 q, float u) {
    float body = sd_rbox(q - vec2(0.0, 1.6 * u), vec2(15.0 * u, 10.8 * u), 4.2 * u);
    float bump = sd_rbox(q - vec2(-2.5 * u, -9.5 * u), vec2(6.0 * u, 3.2 * u), 1.7 * u);
    return min(body, bump);
}

float mic_icon_sdf(vec2 q, float u) {
    float capsule = sd_rbox(q - vec2(0.0, -2.0 * u), vec2(3.3 * u, 6.0 * u), 3.3 * u);
    vec2 qm = q - vec2(0.0, -0.5 * u);
    float ring = abs(length(qm) - 6.0 * u) - 1.0 * u;
    float arc = max(ring, -(q.y + 0.5 * u));
    float stem = sd_seg(q, vec2(0.0, 5.5 * u), vec2(0.0, 8.5 * u)) - 0.9 * u;
    float base = sd_seg(q, vec2(-3.5 * u, 9.0 * u), vec2(3.5 * u, 9.0 * u)) - 0.9 * u;
    return min(min(capsule, arc), min(stem, base));
}

const int DIGIT_MASKS[10] = int[10](63, 6, 91, 79, 102, 109, 125, 7, 127, 111);

float digit_sdf(vec2 p, int d, float h) {
    int mask = DIGIT_MASKS[clamp(d, 0, 9)];
    float w = 0.33 * h;
    float hh = 0.5 * h;
    float th = 0.058 * h;
    float ix = w * 0.70;
    float iy = hh * 0.74;
    float dmin = 1e9;
    if ((mask & 1) != 0)  dmin = min(dmin, sd_seg(p, vec2(-ix, -hh), vec2(ix, -hh)) - th);
    if ((mask & 2) != 0)  dmin = min(dmin, sd_seg(p, vec2(w, -iy), vec2(w, -hh * 0.16)) - th);
    if ((mask & 4) != 0)  dmin = min(dmin, sd_seg(p, vec2(w, hh * 0.16), vec2(w, iy)) - th);
    if ((mask & 8) != 0)  dmin = min(dmin, sd_seg(p, vec2(-ix, hh), vec2(ix, hh)) - th);
    if ((mask & 16) != 0) dmin = min(dmin, sd_seg(p, vec2(-w, hh * 0.16), vec2(-w, iy)) - th);
    if ((mask & 32) != 0) dmin = min(dmin, sd_seg(p, vec2(-w, -iy), vec2(-w, -hh * 0.16)) - th);
    if ((mask & 64) != 0) dmin = min(dmin, sd_seg(p, vec2(-ix, 0.0), vec2(ix, 0.0)) - th);
    return dmin;
}

// 0 = F, 1 = P, 2 = S (used for the "FPS" unit of the framerate indicator).
float letter_sdf(vec2 p, int ch, float h) {
    float w = 0.30 * h;
    float hh = 0.5 * h;
    float th = 0.055 * h;
    float ix = w * 0.78;
    float dmin = 1e9;
    if (ch == 0) {
        dmin = min(dmin, sd_seg(p, vec2(-w, -hh), vec2(-w, hh)) - th);
        dmin = min(dmin, sd_seg(p, vec2(-w, -hh), vec2(ix, -hh)) - th);
        dmin = min(dmin, sd_seg(p, vec2(-w, 0.0), vec2(w * 0.55, 0.0)) - th);
    } else if (ch == 1) {
        dmin = min(dmin, sd_seg(p, vec2(-w, -hh), vec2(-w, hh)) - th);
        dmin = min(dmin, sd_seg(p, vec2(-w, -hh), vec2(ix, -hh)) - th);
        dmin = min(dmin, sd_seg(p, vec2(ix, -hh), vec2(ix, 0.0)) - th);
        dmin = min(dmin, sd_seg(p, vec2(-w, 0.0), vec2(ix, 0.0)) - th);
    } else {
        dmin = min(dmin, sd_seg(p, vec2(-ix, -hh), vec2(ix, -hh)) - th);
        dmin = min(dmin, sd_seg(p, vec2(-ix, -hh), vec2(-ix, 0.0)) - th);
        dmin = min(dmin, sd_seg(p, vec2(-ix, 0.0), vec2(ix, 0.0)) - th);
        dmin = min(dmin, sd_seg(p, vec2(ix, 0.0), vec2(ix, hh)) - th);
        dmin = min(dmin, sd_seg(p, vec2(-ix, hh), vec2(ix, hh)) - th);
    }
    return dmin;
}

void draw_icon(inout vec4 acc, vec2 q, float u, int idx, int active_btn, float enabled) {
    if (idx == 0) {
        // Photo camera
        float a = mix(0.35, 1.0, enabled);
        paint(acc, camera_icon_sdf(q, u), vec4(0.96, 0.98, 1.0, a));
        vec2 lq = q - vec2(0.0, 1.6 * u);
        paint(acc, sd_circle(lq, 5.9 * u), vec4(0.045, 0.065, 0.105, 0.92 * a + 0.08));
        paint(acc, sd_ring(lq, 3.3 * u, 1.05 * u), vec4(0.42, 0.71, 1.0, a));
        paint(acc, sd_circle(q - vec2(8.2 * u, -4.2 * u), 1.35 * u), vec4(0.42, 0.71, 1.0, 0.9 * a));
    } else if (idx == 1) {
        bool is_active = (active_btn == 1);
        if (is_active) {
            paint(acc, sd_rbox(q, vec2(8.4 * u, 8.4 * u), 2.4 * u), vec4(0.97, 0.98, 1.0, 0.96));
        } else {
            float a = mix(0.35, 1.0, enabled);
            float r = 9.6 * u;
            paint_glow(acc, sd_circle(q, r), vec4(1.0, 0.22, 0.26, 0.35 * a), 6.0 * u);
            vec3 red = mix(vec3(1.0, 0.20, 0.24), vec3(1.0, 0.40, 0.35), smoothstep(8.0 * u, -8.0 * u, q.y));
            paint(acc, sd_circle(q, r), vec4(red, a));
            paint(acc, sd_circle(q - vec2(-2.8 * u, -3.0 * u), 3.4 * u), vec4(1.0, 1.0, 1.0, 0.14 * a));
        }
    } else {
        bool is_active = (active_btn == 2);
        if (is_active) {
            paint(acc, sd_rbox(q, vec2(8.4 * u, 8.4 * u), 2.4 * u), vec4(0.97, 0.98, 1.0, 0.96));
        } else {
            float a = mix(0.35, 1.0, enabled);
            vec2 rq = q - vec2(-8.4 * u, -0.8 * u);
            paint_glow(acc, sd_circle(rq, 6.1 * u), vec4(1.0, 0.22, 0.26, 0.32 * a), 4.5 * u);
            vec3 red = mix(vec3(1.0, 0.20, 0.24), vec3(1.0, 0.40, 0.35), smoothstep(5.0 * u, -5.0 * u, rq.y));
            paint(acc, sd_circle(rq, 6.1 * u), vec4(red, a));
            vec2 mq = q - vec2(8.2 * u, -0.2 * u);
            paint(acc, mic_icon_sdf(mq, u * 0.80), vec4(0.95, 0.975, 1.0, a));
        }
    }
}

void main() {
    float u = u_unit;
    float scale = max(u_scale, 1.0);
    vec2 p = vec2(gl_FragCoord.x, u_size.y * scale - gl_FragCoord.y) / scale;
    vec4 acc = vec4(0.0);

    if (u_countdown != 0) {
        acc = vec4(0.0, 0.0, 0.0, 0.34);
    } else if (u_busy > 0.5) {
        acc = vec4(0.0, 0.0, 0.0, 0.45);
    }

    // ---- Bottom control dock ------------------------------------------------
    if (u_countdown == 0 && u_busy < 0.5 && u_enabled != 0) {
        vec2 bar_c = vec2((u_btn[0].x + u_btn[2].x) * 0.5, u_btn[0].y);
        vec2 bar_half = vec2(
            (u_btn[2].x - u_btn[0].x) * 0.5 + u_radius + 14.0 * u,
            u_radius + 10.0 * u
        );
        float dbar = sd_rbox(p - bar_c, bar_half, bar_half.y);
        paint_glow(acc, dbar, vec4(0.0, 0.0, 0.0, 0.34), 14.0 * u);
        paint(acc, dbar, vec4(0.024, 0.033, 0.052, 0.44));
        paint(acc, abs(dbar) - 0.75, vec4(1.0, 1.0, 1.0, 0.13));

        for (int i = 0; i < 3; i++) {
            bool active_rec = (i == 1 && u_rec_mode == 1) || (i == 2 && u_rec_mode == 2);
            bool enabled_i = (u_rec_mode == 0) || active_rec;
            float en = enabled_i ? 1.0 : 0.0;
            float hov = u_hover[i] * en;
            float prs = u_press[i] * en;
            float r = u_radius * (1.0 + 0.065 * hov - 0.06 * prs);
            vec2 q = p - u_btn[i];

            paint_glow(acc, sd_circle(q, r), vec4(0.0, 0.0, 0.0, 0.38), 9.0 * u);
            if (hov > 0.01) {
                paint_glow(acc, sd_circle(q, r), vec4(0.32, 0.66, 1.0, 0.28 * hov), 8.0 * u);
            }

            vec3 fill_rgb;
            float fill_a;
            if (active_rec) {
                float pulse = 0.62 + 0.38 * (0.5 + 0.5 * sin(u_time * 5.2));
                fill_rgb = vec3(0.66, 0.09, 0.12);
                fill_a = mix(0.82, 0.92, pulse);
                paint_glow(acc, sd_circle(q, r), vec4(1.0, 0.18, 0.22, 0.30 * pulse), 9.0 * u);
            } else {
                fill_rgb = mix(vec3(0.055, 0.075, 0.115), vec3(0.10, 0.14, 0.21), hov);
                fill_a = mix(0.58, 0.76, hov);
            }
            // subtle vertical sheen
            float sheen = smoothstep(r, -r, q.y);
            fill_rgb = mix(fill_rgb, vec3(1.0), 0.055 * sheen);
            paint(acc, sd_circle(q, r), vec4(fill_rgb, fill_a));

            vec3 border_col = active_rec ? vec3(1.0, 0.55, 0.55) : mix(vec3(1.0), vec3(0.55, 0.80, 1.0), hov);
            float border_a = active_rec
                ? 0.45 + 0.25 * (0.5 + 0.5 * sin(u_time * 5.2))
                : 0.16 + 0.28 * hov;
            paint(acc, abs(sd_circle(q, r - 0.8 * u)) - 0.8 * u, vec4(border_col, border_a));

            draw_icon(acc, q, u, i, u_rec_mode, en);
        }

    }

    // ---- Countdown ----------------------------------------------------------
    if (u_countdown != 0) {
        vec2 c = vec2(u_size.x * 0.5, u_size.y * 0.43);
        vec2 q = p - c;
        float R = 86.0 * u;
        float th = 5.2 * u;

        paint_glow(acc, sd_circle(q, R + 12.0 * u), vec4(0.0, 0.0, 0.0, 0.42), 18.0 * u);
        paint(acc, sd_circle(q, R + 17.0 * u), vec4(0.020, 0.028, 0.045, 0.56));
        paint(acc, abs(sd_circle(q, R)) - th * 0.5, vec4(1.0, 1.0, 1.0, 0.16));

        float frac = clamp(u_countdown_frac, 0.0, 1.0);
        float end = frac * 6.28318530718;
        if (frac > 0.001) {
            float a = atan(q.x, -q.y);
            if (a < 0.0) a += 6.28318530718;
            float w = 0.028;
            float ang_cov = (1.0 - smoothstep(end - w, end + w, a)) * smoothstep(0.0, w, a);
            // The seam at angle 0 is hidden by the starting round cap.
            if (frac > 0.999) ang_cov = 1.0 - smoothstep(6.28318530718 - 0.05, 6.28318530718, a) * 0.0;
            paint(acc, abs(sd_circle(q, R)) - th * 0.5, vec4(0.34, 0.72, 1.0, 0.96 * ang_cov));
            vec2 start_pt = c + vec2(0.0, -R);
            vec2 end_pt = c + R * vec2(sin(end), -cos(end));
            paint(acc, sd_circle(p - start_pt, th * 0.5), vec4(0.34, 0.72, 1.0, 0.96));
            if (frac < 0.999) {
                paint(acc, sd_circle(p - end_pt, th * 0.5), vec4(0.55, 0.84, 1.0, 0.96));
            }
        }

        int secs = clamp(u_countdown_secs, 0, 99);
        float h = 68.0 * u;
        if (secs >= 10) {
            int tens = secs / 10;
            int ones = secs % 10;
            float off = 0.38 * h;
            paint_glow(acc, digit_sdf(q - vec2(-off, 0.0), tens, h), vec4(0.25, 0.60, 1.0, 0.30), 5.0 * u);
            paint(acc, digit_sdf(q - vec2(-off, 0.0), tens, h), vec4(0.97, 0.985, 1.0, 0.97));
            paint(acc, digit_sdf(q - vec2(off, 0.0), ones, h), vec4(0.97, 0.985, 1.0, 0.97));
        } else {
            paint_glow(acc, digit_sdf(q, secs, h), vec4(0.25, 0.60, 1.0, 0.30), 5.0 * u);
            paint(acc, digit_sdf(q, secs, h), vec4(0.97, 0.985, 1.0, 0.97));
        }
    }

    // ---- Recording HUD ------------------------------------------------------
    if (u_rec_mode > 0) {
        float pill_h = 36.8 * u;
        float half_w = (u_rec_mode == 2 ? 67.2 : 52.8) * u;
        vec2 c = vec2(u_size.x * 0.5, 29.5 * u);
        vec2 q = p - c;
        float pulse = 0.55 + 0.45 * (0.5 + 0.5 * sin(u_time * 5.4));
        float dp = sd_rbox(q, vec2(half_w, pill_h * 0.5), pill_h * 0.5);
        paint_glow(acc, dp, vec4(0.0, 0.0, 0.0, 0.36), 8.0 * u);
        paint(acc, dp, vec4(0.024, 0.033, 0.052, 0.68));
        paint(acc, abs(dp) - 0.64 * u, vec4(1.0, 0.32, 0.34, 0.25 + 0.28 * pulse));

        vec2 dot_c = q - vec2(-half_w + 17.6 * u, 0.0);
        paint_glow(acc, sd_circle(dot_c, 4.8 * u), vec4(1.0, 0.18, 0.22, 0.40 * pulse), 4.8 * u);
        paint(acc, sd_circle(dot_c, 4.48 * u), vec4(1.0, 0.26, 0.28, 0.55 + 0.45 * pulse));

        if (u_rec_mode == 2) {
            vec2 mq = q - vec2(-half_w + 34.4 * u, 0.0);
            paint(acc, mic_icon_sdf(mq, u * 0.528), vec4(0.93, 0.96, 1.0, 0.94));
        }

        int total = int(max(u_rec_secs, 0.0));
        int mins = (total / 60) % 100;
        int secs = total % 60;
        float h = 16.8 * u;
        float bcx = (u_rec_mode == 2 ? 16.0 : 9.6) * u;
        vec2 block = q - vec2(bcx, 0.0);
        float xs[4] = float[4](-1.34 * h, -0.54 * h, 0.54 * h, 1.34 * h);
        int ds[4] = int[4](mins / 10, mins % 10, secs / 10, secs % 10);
        for (int i = 0; i < 4; i++) {
            vec2 dq = block - vec2(xs[i], 0.0);
            paint(acc, digit_sdf(dq, ds[i], h), vec4(0.96, 0.98, 1.0, 0.95));
        }
        paint(acc, sd_circle(block - vec2(0.0, -3.68 * u), 1.48 * u), vec4(0.96, 0.98, 1.0, 0.92));
        paint(acc, sd_circle(block - vec2(0.0, 3.68 * u), 1.48 * u), vec4(0.96, 0.98, 1.0, 0.92));
    }

    // ---- Framerate indicator (top-left) -------------------------------------
    if (u_show_fps != 0) {
        int fps = clamp(int(u_fps + 0.5), 0, 999);
        int digits = (fps >= 100) ? 3 : ((fps >= 10) ? 2 : 1);
        float h = 9.5 * u;
        float digit_advance = 0.84 * h;
        float digit_half = 0.39 * h;
        float unit_h = 6.5 * u;
        float unit_advance = 0.82 * unit_h;
        float unit_half = 0.36 * unit_h;
        float pad = 6.5 * u;
        float gap = 4.0 * u;
        float digits_w = float(digits) * digit_advance;
        float unit_w = 3.0 * unit_advance;
        float pill_h = 19.0 * u;
        float pill_w = 2.0 * pad + digits_w + gap + unit_w;
        vec2 c = vec2(14.0 * u + pill_w * 0.5, 20.5 * u);
        vec2 q = p - c;
        float dp = sd_rbox(q, vec2(pill_w * 0.5, pill_h * 0.5), pill_h * 0.5);
        paint_glow(acc, dp, vec4(0.0, 0.0, 0.0, 0.32), 4.0 * u);
        paint(acc, dp, vec4(0.024, 0.033, 0.052, 0.60));
        paint(acc, abs(dp) - 0.4 * u, vec4(1.0, 1.0, 1.0, 0.14));

        float left = -pill_w * 0.5 + pad;
        int val = fps;
        for (int i = 0; i < 3; i++) {
            if (i < digits) {
                int digit = val % 10;
                val /= 10;
                int pos = digits - 1 - i;
                vec2 dq = q - vec2(left + digit_half + float(pos) * digit_advance, 0.0);
                paint(acc, digit_sdf(dq, digit, h), vec4(0.97, 0.985, 1.0, 0.96));
            }
        }
        float unit_left = left + digits_w + gap + unit_half;
        for (int i = 0; i < 3; i++) {
            vec2 lq = q - vec2(unit_left + float(i) * unit_advance, 0.0);
            paint(acc, letter_sdf(lq, i, unit_h), vec4(0.72, 0.82, 1.0, 0.92));
        }
    }

    // ---- Busy spinner -------------------------------------------------------
    if (u_busy > 0.5) {
        vec2 q = p - u_size * 0.5;
        float R = 36.0 * u;
        float th = 4.2 * u;
        paint_glow(acc, sd_circle(q, R + 16.0 * u), vec4(0.0, 0.0, 0.0, 0.35), 14.0 * u);
        paint(acc, sd_circle(q, R + 16.0 * u), vec4(0.020, 0.028, 0.045, 0.58));
        paint(acc, abs(sd_circle(q, R)) - th * 0.5, vec4(1.0, 1.0, 1.0, 0.16));
        float a = atan(q.x, -q.y);
        if (a < 0.0) a += 6.28318530718;
        float head = mod(u_time * 2.6, 6.28318530718);
        float delta = mod(a - head + 6.28318530718, 6.28318530718);
        float ang_cov = smoothstep(1.55, 1.45, delta);
        paint(acc, abs(sd_circle(q, R)) - th * 0.5, vec4(0.34, 0.72, 1.0, 0.96 * ang_cov));
    }

    // ---- "Saved" check badge ------------------------------------------------
    if (u_saved > 0.001) {
        float a = clamp(u_saved, 0.0, 1.0);
        float sc = 0.85 + 0.15 * smoothstep(0.0, 0.35, a);
        vec2 c = vec2(u_size.x * 0.5, 38.0 * u);
        vec2 q = (p - c) / sc;
        float R = 22.0 * u;
        paint_glow(acc, sd_circle(q, R), vec4(0.0, 0.0, 0.0, 0.35 * a), 9.0 * u);
        paint(acc, sd_circle(q, R), vec4(0.10, 0.62, 0.36, 0.90 * a));
        paint(acc, abs(sd_circle(q, R - 1.0 * u)) - 0.8 * u, vec4(1.0, 1.0, 1.0, 0.28 * a));
        float chk = min(
            sd_seg(q, vec2(-9.0 * u, 0.5 * u), vec2(-2.6 * u, 6.8 * u)),
            sd_seg(q, vec2(-2.6 * u, 6.8 * u), vec2(9.6 * u, -6.6 * u))
        ) - 2.1 * u;
        paint(acc, chk, vec4(0.97, 1.0, 0.98, 0.98 * a));
    }

    // ---- Photo flash --------------------------------------------------------
    if (u_flash > 0.001) {
        float a = clamp(u_flash, 0.0, 1.0);
        acc.rgb = vec3(1.0) * a + acc.rgb * (1.0 - a);
        acc.a = a + acc.a * (1.0 - a);
    }

    out_color = vec4(clamp(acc.rgb, 0.0, 1.0), clamp(acc.a, 0.0, 1.0));
}
"#;

const UNIFORMS: &[&str] = &[
    "u_size",
    "u_scale",
    "u_unit",
    "u_radius",
    "u_btn",
    "u_hover",
    "u_press",
    "u_hover_idx",
    "u_pressed_idx",
    "u_enabled",
    "u_rec_mode",
    "u_countdown",
    "u_countdown_frac",
    "u_countdown_secs",
    "u_flash",
    "u_rec_secs",
    "u_busy",
    "u_saved",
    "u_time",
    "u_show_fps",
    "u_fps",
];

struct GlState {
    gl: glow::Context,
    program: glow::Program,
    vao: glow::VertexArray,
    uniforms: HashMap<&'static str, Option<glow::UniformLocation>>,
    _libs: Vec<libloading::Library>,
}

type GetProcAddress = unsafe extern "C" fn(*const libc::c_uchar) -> *const libc::c_void;

fn load_gl_via(lib: &libloading::Library, symbol_name: &[u8]) -> Option<glow::Context> {
    let symbol: libloading::Symbol<GetProcAddress> = unsafe { lib.get(symbol_name).ok()? };
    let loader = |name: &str| -> *const libc::c_void {
        let Ok(c_name) = CString::new(name) else {
            return std::ptr::null();
        };
        unsafe { symbol(c_name.as_ptr() as *const libc::c_uchar) }
    };
    Some(unsafe { glow::Context::from_loader_function(loader) })
}

impl GlState {
    fn new(uses_es: bool) -> Result<Self, String> {
        let mut libs: Vec<libloading::Library> = Vec::new();
        let mut gl: Option<glow::Context> = None;

        // GLX first (X11), then EGL (Wayland / GTK GLES).
        if let Ok(lib) = unsafe { libloading::Library::new("libGL.so.1") } {
            if let Some(ctx) = load_gl_via(&lib, b"glXGetProcAddressARB\0") {
                gl = Some(ctx);
                libs.push(lib);
            }
        }
        if gl.is_none() {
            if let Ok(lib) = unsafe { libloading::Library::new("libEGL.so.1") } {
                if let Some(ctx) = load_gl_via(&lib, b"eglGetProcAddress\0") {
                    gl = Some(ctx);
                    libs.push(lib);
                }
            }
        }
        let gl = gl.ok_or_else(|| {
            "Impossibile caricare le funzioni OpenGL (libGL/libEGL non disponibili)".to_string()
        })?;

        let (version_line, precision) = if uses_es {
            ("#version 300 es\n", "precision highp float;\n")
        } else {
            ("#version 330 core\n", "")
        };

        let vs_src = format!("{version_line}{VERTEX_SHADER}");
        let fs_src = format!("{version_line}{precision}{FRAGMENT_SHADER_BODY}");

        unsafe {
            let compile = |kind: u32, src: &str, label: &str| -> Result<glow::Shader, String> {
                let shader = gl
                    .create_shader(kind)
                    .map_err(|e| format!("create_shader {label}: {e}"))?;
                gl.shader_source(shader, src);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let log = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    return Err(format!("compilazione shader {label}: {log}"));
                }
                Ok(shader)
            };
            let vs = compile(glow::VERTEX_SHADER, &vs_src, "vertex")?;
            let fs = compile(glow::FRAGMENT_SHADER, &fs_src, "fragment")?;
            let program = gl
                .create_program()
                .map_err(|e| format!("create_program: {e}"))?;
            gl.attach_shader(program, vs);
            gl.attach_shader(program, fs);
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                gl.delete_shader(vs);
                gl.delete_shader(fs);
                return Err(format!("link shader: {log}"));
            }
            gl.delete_shader(vs);
            gl.delete_shader(fs);

            let vao = gl
                .create_vertex_array()
                .map_err(|e| format!("create_vertex_array: {e}"))?;

            let mut uniforms = HashMap::new();
            for name in UNIFORMS {
                let loc = gl.get_uniform_location(program, name);
                uniforms.insert(*name, loc);
            }

            Ok(Self {
                gl,
                program,
                vao,
                uniforms,
                _libs: libs,
            })
        }
    }

    fn loc(&self, name: &str) -> Option<&glow::UniformLocation> {
        self.uniforms.get(name).and_then(|o| o.as_ref())
    }
}

#[derive(Clone, Copy)]
struct Layout {
    unit: f32,
    radius: f32,
    buttons: [(f32, f32); 3],
}

fn compute_layout(width: f32, height: f32) -> Layout {
    let unit = (width.min(height) / 480.0).clamp(0.72, 1.7);
    let radius = 31.0 * unit;
    let spacing = 92.0 * unit;
    let cy = height - 66.0 * unit;
    let cx = width * 0.5;
    let buttons = [
        (cx - spacing, cy),
        (cx, cy),
        (cx + spacing, cy),
    ];
    Layout {
        unit,
        radius,
        buttons,
    }
}

struct CountdownState {
    deadline: Instant,
    total_secs: u32,
}

struct Shared {
    on_action: Option<Rc<dyn Fn(OverlayAction)>>,
    hover_idx: Option<usize>,
    pressed_idx: Option<usize>,
    hover_amt: [f32; 4],
    press_amt: [f32; 4],
    time: f32,
    last_frame_us: i64,
    tick_running: bool,
    enabled: bool,
    rec_mode: u8,
    countdown: Option<CountdownState>,
    flash: f32,
    rec_elapsed: f64,
    busy: bool,
    saved_started: Option<Instant>,
    saved_until: Option<Instant>,
    saved_alpha: f32,
    show_fps: bool,
    fps: f32,
    gl: Option<GlState>,
}

impl Shared {
    fn is_recording(&self) -> bool {
        self.rec_mode > 0
    }

    fn index_enabled(&self, idx: usize) -> bool {
        if !self.enabled || self.busy || self.countdown.is_some() {
            return false;
        }
        match idx {
            0 => !self.is_recording(),
            1 => !self.is_recording() || self.rec_mode == 1,
            2 => !self.is_recording() || self.rec_mode == 2,
            _ => false,
        }
    }

    fn hit_test(&self, layout: &Layout, x: f32, y: f32) -> Option<usize> {
        for (i, (cx, cy)) in layout.buttons.iter().enumerate() {
            let dx = x - cx;
            let dy = y - cy;
            if dx * dx + dy * dy <= (layout.radius * 1.14).powi(2) && self.index_enabled(i) {
                return Some(i);
            }
        }
        None
    }

    fn needs_anim(&self) -> bool {
        !self.tick_running && self.has_animation()
    }

    fn has_animation(&self) -> bool {
        if self.rec_mode > 0 || self.countdown.is_some() || self.busy || self.flash > 0.001 {
            return true;
        }
        if self.saved_started.is_some() || self.saved_alpha > 0.001 {
            return true;
        }
        for i in 0..4 {
            let ht = if self.hover_idx == Some(i) && self.index_enabled(i) { 1.0 } else { 0.0 };
            let pt = if self.pressed_idx == Some(i) { 1.0 } else { 0.0 };
            if (self.hover_amt[i] - ht).abs() > 0.004 || (self.press_amt[i] - pt).abs() > 0.004 {
                return true;
            }
        }
        false
    }

    /// Advances animations; returns true when the frame loop must continue.
    fn step(&mut self, frame_time_us: i64) -> bool {
        self.time = frame_time_us as f32 / 1_000_000.0;
        let dt = if self.last_frame_us > 0 {
            (((frame_time_us - self.last_frame_us) as f32) / 1_000_000.0).clamp(0.0, 0.1)
        } else {
            1.0 / 60.0
        };
        self.last_frame_us = frame_time_us;
        let k = 1.0 - (-dt * 15.0).exp();
        for i in 0..4 {
            let ht = if self.hover_idx == Some(i) && self.index_enabled(i) { 1.0 } else { 0.0 };
            let pt = if self.pressed_idx == Some(i) { 1.0 } else { 0.0 };
            self.hover_amt[i] += (ht - self.hover_amt[i]) * k;
            if (self.hover_amt[i] - ht).abs() < 0.002 {
                self.hover_amt[i] = ht;
            }
            self.press_amt[i] += (pt - self.press_amt[i]) * k;
            if (self.press_amt[i] - pt).abs() < 0.002 {
                self.press_amt[i] = pt;
            }
        }
        if self.flash > 0.0 {
            self.flash = (self.flash - dt * 2.8).max(0.0);
        }
        // Saved badge envelope
        if let (Some(started), Some(until)) = (self.saved_started, self.saved_until) {
            let now = Instant::now();
            if now >= until {
                self.saved_started = None;
                self.saved_until = None;
                self.saved_alpha = 0.0;
            } else {
                let elapsed = now.saturating_duration_since(started).as_secs_f32();
                let remaining = until.saturating_duration_since(now).as_secs_f32();
                let fade_in = (elapsed / 0.16).clamp(0.0, 1.0);
                let fade_out = (remaining / 0.30).clamp(0.0, 1.0);
                self.saved_alpha = fade_in.min(fade_out);
            }
        }
        self.has_animation()
    }
}

#[derive(Clone)]
pub struct OverlayController {
    area: gtk::GLArea,
    shared: Rc<RefCell<Shared>>,
}

impl OverlayController {
    pub fn set_action_handler<F: Fn(OverlayAction) + 'static>(&self, handler: F) {
        self.shared.borrow_mut().on_action = Some(Rc::new(handler));
    }

    fn request_tick(&self) {
        let should_start = {
            let s = self.shared.borrow();
            !s.tick_running && s.needs_anim()
        };
        if should_start {
            self.shared.borrow_mut().tick_running = true;
            let shared = self.shared.clone();
            self.area.add_tick_callback(move |area, clock| {
                let keep_going = {
                    let mut s = shared.borrow_mut();
                    let keep = s.step(clock.frame_time());
                    if !keep {
                        s.tick_running = false;
                    }
                    keep
                };
                area.queue_render();
                if keep_going {
                    glib::ControlFlow::Continue
                } else {
                    glib::ControlFlow::Break
                }
            });
        }
        self.area.queue_render();
    }

    pub fn set_enabled(&self, enabled: bool) {
        {
            let mut s = self.shared.borrow_mut();
            s.enabled = enabled;
            if !enabled {
                s.hover_idx = None;
                s.pressed_idx = None;
            }
        }
        self.request_tick();
    }

    pub fn set_recording_mode(&self, mode: u8) {
        {
            let mut s = self.shared.borrow_mut();
            s.rec_mode = mode;
            // Re-validate hover/press selection against the new enabled set.
            if let Some(h) = s.hover_idx {
                if !s.index_enabled(h) {
                    s.hover_idx = None;
                }
            }
            if let Some(p) = s.pressed_idx {
                if !s.index_enabled(p) {
                    s.pressed_idx = None;
                }
            }
        }
        self.request_tick();
    }

    pub fn start_countdown(&self, secs: u32) {
        if secs == 0 {
            return;
        }
        {
            let mut s = self.shared.borrow_mut();
            s.countdown = Some(CountdownState {
                deadline: Instant::now() + std::time::Duration::from_secs(secs as u64),
                total_secs: secs,
            });
            s.hover_idx = None;
            s.pressed_idx = None;
        }
        self.request_tick();
    }

    pub fn stop_countdown(&self) {
        self.shared.borrow_mut().countdown = None;
        self.request_tick();
    }

    pub fn flash(&self) {
        self.shared.borrow_mut().flash = 1.0;
        self.request_tick();
    }

    pub fn set_recording_elapsed(&self, secs: f64) {
        self.shared.borrow_mut().rec_elapsed = secs;
        self.request_tick();
    }

    pub fn show_widget(&self) {
        self.area.show();
        self.area.queue_render();
    }

    pub fn hide_widget(&self) {
        self.area.hide();
    }

    pub fn has_allocation(&self) -> bool {
        self.area.allocated_width() > 1 && self.area.allocated_height() > 1
    }

    pub fn set_framerate(&self, show: bool, fps: f32) {
        let changed = {
            let mut s = self.shared.borrow_mut();
            let changed = s.show_fps != show || (s.fps - fps).abs() > 0.001;
            s.show_fps = show;
            s.fps = fps.max(0.0);
            changed
        };
        if changed {
            self.request_tick();
        }
    }

    pub fn set_busy(&self, busy: bool) {
        {
            let mut s = self.shared.borrow_mut();
            s.busy = busy;
            if busy {
                s.hover_idx = None;
                s.pressed_idx = None;
            }
        }
        self.request_tick();
    }

    pub fn show_saved(&self) {
        let now = Instant::now();
        {
            let mut s = self.shared.borrow_mut();
            s.saved_started = Some(now);
            s.saved_until = Some(now + std::time::Duration::from_millis(1400));
            s.saved_alpha = 0.001;
        }
        self.request_tick();
    }
}

pub fn create_overlay() -> (OverlayController, gtk::GLArea) {
    let area = gtk::GLArea::new();
    // The overlay is shown explicitly only once the preview has received its
    // first frame and the GLArea has a valid allocation.
    area.set_no_show_all(true);
    area.set_has_alpha(true);
    area.set_has_depth_buffer(false);
    area.set_has_stencil_buffer(false);
    area.set_auto_render(true);
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_can_focus(false);
    area.add_events(
        gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK
            | gdk::EventMask::ENTER_NOTIFY_MASK,
    );

    let shared = Rc::new(RefCell::new(Shared {
        on_action: None,
        hover_idx: None,
        pressed_idx: None,
        hover_amt: [0.0; 4],
        press_amt: [0.0; 4],
        time: 0.0,
        last_frame_us: 0,
        tick_running: false,
        enabled: false,
        rec_mode: 0,
        countdown: None,
        flash: 0.0,
        rec_elapsed: 0.0,
        busy: false,
        saved_started: None,
        saved_until: None,
        saved_alpha: 0.0,
        show_fps: false,
        fps: 0.0,
        gl: None,
    }));

    let controller = OverlayController {
        area: area.clone(),
        shared: shared.clone(),
    };

    // Render callback ---------------------------------------------------------
    {
        let shared = shared.clone();
        area.connect_render(move |area, ctx| {
            let mut s = shared.borrow_mut();
            if s.gl.is_none() {
                match GlState::new(ctx.uses_es()) {
                    Ok(gl) => s.gl = Some(gl),
                    Err(err) => {
                        eprintln!("Overlay OpenGL non inizializzato: {err}");
                        return glib::Propagation::Stop;
                    }
                }
            }

            let scale = area.scale_factor().max(1) as f32;
            let logical_w = area.allocated_width().max(1) as f32;
            let logical_h = area.allocated_height().max(1) as f32;
            let fb_w = (logical_w * scale).round() as i32;
            let fb_h = (logical_h * scale).round() as i32;
            let layout = compute_layout(logical_w, logical_h);
            let now = Instant::now();

            let (countdown_active, countdown_frac, countdown_secs) = match &s.countdown {
                Some(cd) => {
                    let remaining = cd.deadline.saturating_duration_since(now).as_secs_f32();
                    let total = cd.total_secs.max(1) as f32;
                    let frac = (remaining / total).clamp(0.0, 1.0);
                    let secs = remaining.ceil().clamp(0.0, 99.0) as i32;
                    (1, frac, secs)
                }
                None => (0, 0.0, 0),
            };

            let Some(gl_state) = s.gl.as_ref() else {
                return glib::Propagation::Stop;
            };
            let gl = &gl_state.gl;
            let btn_flat: [f32; 6] = [
                layout.buttons[0].0,
                layout.buttons[0].1,
                layout.buttons[1].0,
                layout.buttons[1].1,
                layout.buttons[2].0,
                layout.buttons[2].1,
            ];
            let hover: [f32; 4] = s.hover_amt;
            let press: [f32; 4] = s.press_amt;

            unsafe {
                gl.viewport(0, 0, fb_w, fb_h);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.use_program(Some(gl_state.program));
                gl.bind_vertex_array(Some(gl_state.vao));

                let loc = |name: &str| gl_state.loc(name);
                gl.uniform_2_f32(loc("u_size"), logical_w, logical_h);
                gl.uniform_1_f32(loc("u_scale"), scale);
                gl.uniform_1_f32(loc("u_unit"), layout.unit);
                gl.uniform_1_f32(loc("u_radius"), layout.radius);
                gl.uniform_2_f32_slice(loc("u_btn"), &btn_flat);
                gl.uniform_1_f32_slice(loc("u_hover"), &hover);
                gl.uniform_1_f32_slice(loc("u_press"), &press);
                gl.uniform_1_i32(
                    loc("u_hover_idx"),
                    s.hover_idx.map(|i| i as i32).unwrap_or(-1),
                );
                gl.uniform_1_i32(
                    loc("u_pressed_idx"),
                    s.pressed_idx.map(|i| i as i32).unwrap_or(-1),
                );
                gl.uniform_1_i32(loc("u_enabled"), i32::from(s.enabled));
                gl.uniform_1_i32(loc("u_rec_mode"), s.rec_mode as i32);
                gl.uniform_1_i32(loc("u_countdown"), countdown_active);
                gl.uniform_1_f32(loc("u_countdown_frac"), countdown_frac);
                gl.uniform_1_i32(loc("u_countdown_secs"), countdown_secs);
                gl.uniform_1_f32(loc("u_flash"), s.flash);
                gl.uniform_1_f32(loc("u_rec_secs"), s.rec_elapsed as f32);
                gl.uniform_1_f32(loc("u_busy"), if s.busy { 1.0 } else { 0.0 });
                gl.uniform_1_f32(loc("u_saved"), s.saved_alpha);
                gl.uniform_1_f32(loc("u_time"), s.time);
                gl.uniform_1_i32(loc("u_show_fps"), i32::from(s.show_fps));
                gl.uniform_1_f32(loc("u_fps"), s.fps);

                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.bind_vertex_array(None);
            }
            glib::Propagation::Proceed
        });
    }

    // Pointer input -----------------------------------------------------------
    {
        let ctrl = controller.clone();
        area.connect_motion_notify_event(move |area, event| {
            let (x, y) = event.position();
            let w = area.allocated_width().max(1) as f32;
            let h = area.allocated_height().max(1) as f32;
            let layout = compute_layout(w, h);
            let new_hover = ctrl.shared.borrow().hit_test(&layout, x as f32, y as f32);
            let changed = {
                let mut s = ctrl.shared.borrow_mut();
                if s.hover_idx != new_hover {
                    s.hover_idx = new_hover;
                    true
                } else {
                    false
                }
            };
            if changed {
                ctrl.request_tick();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let ctrl = controller.clone();
        area.connect_leave_notify_event(move |_area, _event| {
            let changed = {
                let mut s = ctrl.shared.borrow_mut();
                let had = s.hover_idx.is_some();
                s.hover_idx = None;
                had
            };
            if changed {
                ctrl.request_tick();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let ctrl = controller.clone();
        area.connect_button_press_event(move |area, event| {
            if event.button() != 1 {
                return glib::Propagation::Proceed;
            }
            let (x, y) = event.position();
            let w = area.allocated_width().max(1) as f32;
            let h = area.allocated_height().max(1) as f32;
            let layout = compute_layout(w, h);
            let hit = ctrl.shared.borrow().hit_test(&layout, x as f32, y as f32);
            if let Some(idx) = hit {
                {
                    let mut s = ctrl.shared.borrow_mut();
                    s.hover_idx = Some(idx);
                    s.pressed_idx = Some(idx);
                }
                ctrl.request_tick();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    {
        let ctrl = controller.clone();
        area.connect_button_release_event(move |area, event| {
            if event.button() != 1 {
                return glib::Propagation::Proceed;
            }
            let (x, y) = event.position();
            let w = area.allocated_width().max(1) as f32;
            let h = area.allocated_height().max(1) as f32;
            let layout = compute_layout(w, h);
            let pressed = ctrl.shared.borrow_mut().pressed_idx.take();
            let Some(idx) = pressed else {
                return glib::Propagation::Proceed;
            };
            let hit = ctrl.shared.borrow().hit_test(&layout, x as f32, y as f32);
            let action = if hit == Some(idx) {
                match idx {
                    0 => Some(OverlayAction::Photo),
                    1 => Some(OverlayAction::RecordVideo),
                    2 => Some(OverlayAction::RecordAudio),
                    _ => None,
                }
            } else {
                None
            };
            let cb = ctrl.shared.borrow().on_action.clone();
            ctrl.request_tick();
            if let (Some(action), Some(cb)) = (action, cb) {
                cb(action);
            }
            glib::Propagation::Stop
        });
    }

    (controller, area)
}
