//! Blurs what is already drawn behind a modal, with a small OpenGL shader.

use std::sync::{Arc, Mutex};

use eframe::egui::{self, Id, LayerId, Order, PaintCallback, Shape};
use eframe::egui_glow::{CallbackFn, Painter};
use eframe::glow::{self, HasContext};

const VERTEX: &str = r#"#version 330 core
out vec2 uv;
void main() {
    float x = (gl_VertexID == 1 || gl_VertexID == 4 || gl_VertexID == 5) ? 1.0 : -1.0;
    float y = (gl_VertexID == 2 || gl_VertexID == 3 || gl_VertexID == 5) ? 1.0 : -1.0;
    uv = vec2(x, y) * 0.5 + 0.5;
    gl_Position = vec4(x, y, 0.0, 1.0);
}
"#;

const FRAGMENT: &str = r#"#version 330 core
in vec2 uv;
out vec4 color;
uniform sampler2D picture;
uniform float spacing;
void main() {
    vec2 texel = 1.0 / vec2(textureSize(picture, 0));
    vec4 sum = vec4(0.0);
    float total = 0.0;
    for (int y = -4; y <= 4; y++) {
        for (int x = -4; x <= 4; x++) {
            vec2 offset = vec2(float(x), float(y)) * spacing * texel;
            float weight = exp(-float(x * x + y * y) / 18.0);
            sum += texture(picture, uv + offset) * weight;
            total += weight;
        }
    }
    color = sum / total;
}
"#;

struct Resources {
    program: glow::Program,
    vao: glow::VertexArray,
    texture: glow::Texture,
    size: [u32; 2],
    sampler: Option<glow::UniformLocation>,
    spacing: Option<glow::UniformLocation>,
}

#[derive(Clone, Default)]
pub struct Backdrop {
    resources: Arc<Mutex<Option<Resources>>>,
}

impl Backdrop {
    /// Blurs by `amount` of the full strength, so the blur can fade in.
    pub fn paint(&self, ctx: &egui::Context, amount: f32) {
        if amount <= 0.02 {
            return;
        }
        let resources = self.resources.clone();
        let callback =
            CallbackFn::new(move |info, painter| blur(&resources, amount, info, painter));
        let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::unique("backdrop-blur")));
        painter.add(Shape::Callback(PaintCallback {
            rect: ctx.content_rect(),
            callback: Arc::new(callback),
        }));
    }
}

fn create(gl: &glow::Context) -> Option<Resources> {
    // SAFETY: the GL context is current on this thread during a paint callback.
    unsafe {
        let program = gl.create_program().ok()?;
        let vertex = gl.create_shader(glow::VERTEX_SHADER).ok()?;
        gl.shader_source(vertex, VERTEX);
        gl.compile_shader(vertex);
        if !gl.get_shader_compile_status(vertex) {
            gl.delete_shader(vertex);
            gl.delete_program(program);
            return None;
        }
        let fragment = gl.create_shader(glow::FRAGMENT_SHADER).ok()?;
        gl.shader_source(fragment, FRAGMENT);
        gl.compile_shader(fragment);
        if !gl.get_shader_compile_status(fragment) {
            gl.delete_shader(vertex);
            gl.delete_shader(fragment);
            gl.delete_program(program);
            return None;
        }
        gl.attach_shader(program, vertex);
        gl.attach_shader(program, fragment);
        gl.link_program(program);
        gl.delete_shader(vertex);
        gl.delete_shader(fragment);
        if !gl.get_program_link_status(program) {
            gl.delete_program(program);
            return None;
        }
        let texture = gl.create_texture().ok()?;
        let vao = gl.create_vertex_array().ok()?;
        Some(Resources {
            sampler: gl.get_uniform_location(program, "picture"),
            spacing: gl.get_uniform_location(program, "spacing"),
            program,
            vao,
            texture,
            size: [0, 0],
        })
    }
}

fn blur(
    shared: &Mutex<Option<Resources>>,
    amount: f32,
    info: egui::PaintCallbackInfo,
    painter: &Painter,
) {
    let gl = painter.gl();
    let [width, height] = info.screen_size_px;
    if width == 0 || height == 0 {
        return;
    }
    let Ok(mut guard) = shared.lock() else {
        return;
    };
    if guard.is_none() {
        *guard = create(gl);
    }
    let Some(res) = guard.as_mut() else {
        return;
    };
    // SAFETY: the GL context is current and egui restores its own state after the callback.
    unsafe {
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(res.texture));
        if res.size != [width, height] {
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            for (name, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
            }
            res.size = [width, height];
        }
        gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, width as i32, height as i32);
        gl.use_program(Some(res.program));
        gl.uniform_1_i32(res.sampler.as_ref(), 0);
        gl.uniform_1_f32(res.spacing.as_ref(), 2.0 * amount * info.pixels_per_point);
        gl.bind_vertex_array(Some(res.vao));
        gl.disable(glow::BLEND);
        gl.draw_arrays(glow::TRIANGLES, 0, 6);
    }
}
