use std::time::Instant;

use nsh_core::prelude::Instance;
use skia_safe::{Color4f, Paint, Point, Rect};

use crate::{
    canvas::SkSurface,
    objects::{SkFont, SkImage, read_pixels},
    scene::{Nodes, SkNode},
    value::Value,
};

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 250.0;
const CHECKSUM_FRAMES: [usize; 3] = [0, 7, 50];
// why: matches RecorderBenchmark.cpp's 64-bit seed literal instead of standard FNV-1a offset basis.
const FNV_OFFSET_BASIS: u64 = 1_469_598_103_934_665_603;
const FNV_PRIME: u64 = 1_099_511_628_211;

enum Anim {
    Transform { node: SkNode, x: f64, y: f64 },
    Color { node: SkNode },
    Size { node: SkNode, prop: &'static str },
    PathEnd { node: SkNode },
    Opacity { node: SkNode },
    CircleX { node: SkNode, base_x: f64 },
}

struct Scene {
    root: SkNode,
    anims: Vec<Anim>,
}

impl Scene {
    fn update(&self, frame: usize) -> Result<(), String> {
        for anim in &self.anims {
            match anim {
                Anim::Transform { node, x, y } => {
                    let tx = x + (frame % 10) as f64;
                    let rotate = frame as f64 / 100.0;
                    node.set("transform".into(), transform_value(tx, *y, Some(rotate)))?;
                }
                Anim::Color { node } => {
                    let color = Color4f::new((frame % 255) as f32 / 255.0, 100.0 / 255.0, 50.0 / 255.0, 1.0);
                    node.set("color".into(), Value::Color(color))?;
                }
                Anim::Size { node, prop } => {
                    node.set((*prop).into(), Value::Number((4 + (frame % 5)) as f64))?;
                }
                Anim::PathEnd { node } => {
                    node.set("end".into(), Value::Number(0.5 + (frame % 5) as f64 * 0.1))?;
                }
                Anim::Opacity { node } => {
                    node.set("opacity".into(), Value::Number((frame % 100) as f64 / 100.0))?;
                }
                Anim::CircleX { node, base_x } => {
                    node.set("cx".into(), Value::Number(base_x + (frame % 40) as f64))?;
                }
            }
        }
        Ok(())
    }
}

struct Timing {
    median_us: f64,
    p95_us: f64,
}

fn rgb(hex: u32) -> Color4f {
    let channel = |shift: u32| ((hex >> shift) & 0xff) as f32 / 255.0;
    Color4f::new(channel(16), channel(8), channel(0), 1.0)
}

fn point(x: f64, y: f64) -> Value {
    Value::Fields(Box::new([("x".into(), Value::Number(x)), ("y".into(), Value::Number(y))]))
}

fn rect_value(x: f64, y: f64, width: f64, height: f64) -> Value {
    Value::Fields(Box::new([
        ("x".into(), Value::Number(x)),
        ("y".into(), Value::Number(y)),
        ("width".into(), Value::Number(width)),
        ("height".into(), Value::Number(height)),
    ]))
}

fn xform_value(scos: f64, ssin: f64, tx: f64, ty: f64) -> Value {
    Value::Fields(Box::new([
        ("scos".into(), Value::Number(scos)),
        ("ssin".into(), Value::Number(ssin)),
        ("tx".into(), Value::Number(tx)),
        ("ty".into(), Value::Number(ty)),
    ]))
}

fn transform_value(tx: f64, ty: f64, rotate: Option<f64>) -> Value {
    let mut ops = Vec::with_capacity(if rotate.is_some() { 3 } else { 2 });
    ops.push(Value::Fields(Box::new([("translateX".into(), Value::Number(tx))])));
    ops.push(Value::Fields(Box::new([("translateY".into(), Value::Number(ty))])));
    if let Some(angle) = rotate {
        ops.push(Value::Fields(Box::new([("rotate".into(), Value::Number(angle))])));
    }
    Value::List(ops.into_boxed_slice())
}

fn make_node(kind: &str) -> SkNode {
    SkNode::new(kind.into()).unwrap_or_else(|e| panic!("failed to create node {kind}: {e}"))
}

fn set_prop(node: &SkNode, name: &str, value: Value) {
    node.set(name.into(), value).unwrap_or_else(|e| panic!("failed to set {name}: {e}"));
}

fn make_gradient(start_x: f64, start_y: f64, end_x: f64, end_y: f64) -> SkNode {
    let gradient = make_node("LinearGradient");
    set_prop(&gradient, "start", point(start_x, start_y));
    set_prop(&gradient, "end", point(end_x, end_y));
    set_prop(&gradient, "colors", Value::Colors(Box::new([rgb(0x61dafb), rgb(0xfb61da), rgb(0xdafb61)])));
    gradient
}

fn make_blur() -> SkNode {
    let blur = make_node("BlurImageFilter");
    set_prop(&blur, "blur", Value::Number(2.0));
    set_prop(&blur, "mode", Value::Text("decal".into()));
    blur
}

fn make_atlas_image() -> Instance<SkImage> {
    let surface = SkSurface::make(2, 2).expect("2x2 raster surface");
    surface
        .get_canvas()
        .draw(|c| {
            c.clear(rgb(0x3498db).to_color());
            let mut paint = Paint::default();
            paint.set_color4f(rgb(0xfb61da), None);
            c.draw_rect(Rect::from_xywh(1.0, 0.0, 1.0, 1.0), &paint);
            paint.set_color4f(rgb(0xdafb61), None);
            c.draw_rect(Rect::from_xywh(0.0, 1.0, 1.0, 1.0), &paint);
        })
        .expect("draw atlas surface");
    surface.make_image_snapshot(None, None).expect("atlas image snapshot")
}

fn build_scene(nodes: usize, animated: usize, effects: u8) -> Scene {
    let mut groups = Vec::with_capacity(nodes);
    let mut anims = Vec::with_capacity(animated);
    let mut count = 0;

    for i in 0..nodes {
        let x = ((i % 40) * 10) as f64;
        let y = ((i / 40) * 10) as f64;
        let mut kind = None;
        if count < animated && ((i + 1) * animated) / nodes > (i * animated) / nodes {
            kind = Some(count % 4);
            count += 1;
        }

        let group = make_node("Group");
        set_prop(&group, "transform", transform_value(x, y, None));

        let shape_kind = i % 4;
        let shape = match shape_kind {
            0 => {
                let circle = make_node("Circle");
                set_prop(&circle, "cx", Value::Number(4.0));
                set_prop(&circle, "cy", Value::Number(4.0));
                set_prop(&circle, "r", Value::Number(4.0));
                circle
            }
            1 => {
                let rect = make_node("Rect");
                set_prop(&rect, "x", Value::Number(0.0));
                set_prop(&rect, "y", Value::Number(0.0));
                set_prop(&rect, "width", Value::Number(8.0));
                set_prop(&rect, "height", Value::Number(8.0));
                rect
            }
            2 => {
                let rrect = make_node("RRect");
                set_prop(&rrect, "x", Value::Number(0.0));
                set_prop(&rrect, "y", Value::Number(0.0));
                set_prop(&rrect, "width", Value::Number(8.0));
                set_prop(&rrect, "height", Value::Number(8.0));
                set_prop(&rrect, "r", Value::Number(2.0));
                rrect
            }
            _ => {
                let path = make_node("Path");
                set_prop(&path, "path", Value::Text("M 0 0 L 8 8 L 0 8 Z".into()));
                set_prop(&path, "start", Value::Number(0.0));
                set_prop(&path, "end", Value::Number(1.0));
                set_prop(&path, "style", Value::Text("stroke".into()));
                set_prop(&path, "strokeWidth", Value::Number(1.0));
                path
            }
        };
        set_prop(&shape, "color", Value::Color(rgb(0x3498db)));

        let mut shape_effects = Vec::new();
        if effects == 2 && i % 4 == 0 {
            shape_effects.push(make_blur().rc());
        }
        if effects == 2 || (effects == 1 && shape_kind == 2) {
            shape_effects.push(make_gradient(0.0, 0.0, 8.0, 8.0).rc());
        }
        if !shape_effects.is_empty() {
            shape.set_children(Nodes(shape_effects));
        }

        group.set_children(Nodes(vec![shape.rc()]));
        groups.push(group.rc());

        match kind {
            Some(0) => anims.push(Anim::Transform { node: group, x, y }),
            Some(1) => anims.push(Anim::Color { node: shape }),
            Some(2) if shape_kind == 0 => anims.push(Anim::Size { node: shape, prop: "r" }),
            Some(2) if shape_kind == 3 => anims.push(Anim::PathEnd { node: shape }),
            Some(2) => anims.push(Anim::Size { node: shape, prop: "width" }),
            Some(3) => anims.push(Anim::Opacity { node: shape }),
            _ => {}
        }
    }

    let root = make_node("Group");
    root.set_children(Nodes(groups));
    Scene { root, anims }
}

fn build_cached_scene() -> Scene {
    let gradient = make_gradient(10.0, 10.0, 80.0, 60.0);
    let blur = make_blur();
    let color_filter = make_node("MatrixColorFilter");
    let color_matrix =
        [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.9, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    set_prop(&color_filter, "matrix", Value::Floats(Box::new(color_matrix)));
    let dash = make_node("DashPathEffect");
    set_prop(&dash, "intervals", Value::Floats(Box::new([4.0, 2.0])));
    set_prop(&dash, "phase", Value::Number(0.0));

    let path = make_node("Path");
    set_prop(&path, "path", Value::Text("M 10 10 L 80 10 L 80 60 L 10 60 Z".into()));
    set_prop(&path, "start", Value::Number(0.1));
    set_prop(&path, "end", Value::Number(0.9));
    set_prop(&path, "style", Value::Text("stroke".into()));
    set_prop(&path, "strokeWidth", Value::Number(2.0));
    set_prop(&path, "color", Value::Color(rgb(0x3498db)));
    path.set_children(Nodes(vec![gradient.rc(), blur.rc(), color_filter.rc(), dash.rc()]));

    let vertices = make_node("Vertices");
    set_prop(&vertices, "mode", Value::Text("triangles".into()));
    set_prop(
        &vertices,
        "vertices",
        Value::Points(Box::new([
            Point::new(100.0, 10.0),
            Point::new(160.0, 10.0),
            Point::new(160.0, 70.0),
            Point::new(100.0, 70.0),
        ])),
    );
    let vertex_colors = [rgb(0x61dafb), rgb(0xfb61da), rgb(0xdafb61), rgb(0x3498db)];
    set_prop(&vertices, "colors", Value::Colors(Box::new(vertex_colors)));
    set_prop(&vertices, "indices", Value::Floats(Box::new([0.0, 1.0, 2.0, 0.0, 2.0, 3.0])));

    let atlas = make_node("Atlas");
    set_prop(&atlas, "image", Value::Image(make_atlas_image()));
    let sprites = [rect_value(0.0, 0.0, 2.0, 2.0), rect_value(0.0, 0.0, 2.0, 2.0)];
    set_prop(&atlas, "sprites", Value::List(Box::new(sprites)));
    set_prop(
        &atlas,
        "transforms",
        Value::List(Box::new([xform_value(10.0, 0.0, 180.0, 20.0), xform_value(10.0, 0.0, 210.0, 20.0)])),
    );
    set_prop(&atlas, "colors", Value::Colors(Box::new([rgb(0x61dafb), rgb(0xfb61da)])));
    set_prop(&atlas, "colorBlendMode", Value::Text("modulate".into()));

    let text = make_node("Text");
    let font = Instance::new(SkFont::new(None, Some(12.0)));
    set_prop(&text, "font", Value::Font(font));
    set_prop(&text, "text", Value::Text("bench".into()));
    set_prop(&text, "x", Value::Number(10.0));
    set_prop(&text, "y", Value::Number(100.0));
    set_prop(&text, "color", Value::Color(rgb(0x3498db)));

    let moving = make_node("Circle");
    set_prop(&moving, "cx", Value::Number(280.0));
    set_prop(&moving, "cy", Value::Number(40.0));
    set_prop(&moving, "r", Value::Number(12.0));
    set_prop(&moving, "color", Value::Color(rgb(0xfb61da)));

    let root = make_node("Group");
    root.set_children(Nodes(vec![path.rc(), vertices.rc(), atlas.rc(), text.rc(), moving.rc()]));
    Scene { root, anims: vec![Anim::CircleX { node: moving, base_x: 280.0 }] }
}

fn build_grouped_static_scene(groups: usize, shapes_per_group: usize) -> Scene {
    let mut children = Vec::with_capacity(groups + 1);
    for g in 0..groups {
        let group = make_node("Group");
        let gx = ((g % 4) * 90) as f64;
        let gy = ((g / 4) * 60) as f64;
        set_prop(&group, "transform", transform_value(gx, gy, None));
        let mut shapes = Vec::with_capacity(shapes_per_group);
        for s in 0..shapes_per_group {
            let sx = ((s % 4) * 18) as f64;
            let sy = ((s / 4) * 18) as f64;
            let shape = match s % 3 {
                0 => {
                    let rect = make_node("Rect");
                    set_prop(&rect, "x", Value::Number(sx));
                    set_prop(&rect, "y", Value::Number(sy));
                    set_prop(&rect, "width", Value::Number(14.0));
                    set_prop(&rect, "height", Value::Number(14.0));
                    rect
                }
                1 => {
                    let circle = make_node("Circle");
                    set_prop(&circle, "cx", Value::Number(sx + 7.0));
                    set_prop(&circle, "cy", Value::Number(sy + 7.0));
                    set_prop(&circle, "r", Value::Number(7.0));
                    circle
                }
                _ => {
                    let path = make_node("Path");
                    set_prop(&path, "path", Value::Text("M 0 0 L 14 14 L 0 14 Z".into()));
                    set_prop(&path, "transform", transform_value(sx, sy, None));
                    path
                }
            };
            set_prop(&shape, "color", Value::Color(rgb(0x3498db)));
            if s % 2 == 0 {
                shape.set_children(Nodes(vec![make_gradient(sx, sy, sx + 14.0, sy + 14.0).rc()]));
            }
            shapes.push(shape.rc());
        }
        group.set_children(Nodes(shapes));
        children.push(group.rc());
    }
    let moving = make_node("Circle");
    set_prop(&moving, "cx", Value::Number(20.0));
    set_prop(&moving, "cy", Value::Number(220.0));
    set_prop(&moving, "r", Value::Number(12.0));
    set_prop(&moving, "color", Value::Color(rgb(0xfb61da)));
    children.push(moving.rc());

    let root = make_node("Group");
    root.set_children(Nodes(children));
    Scene { root, anims: vec![Anim::CircleX { node: moving, base_x: 20.0 }] }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let idx = (p * (sorted.len() - 1) as f64) as usize;
    sorted[idx]
}

fn measure(scene: &Scene, frames: usize) -> Result<Timing, String> {
    let frames = frames.max(1);
    let warmup = (frames / 10).max(10);
    let mut samples = Vec::with_capacity(frames);
    for frame in 0..warmup + frames {
        scene.update(frame)?;
        let start = Instant::now();
        scene.root.picture(WIDTH, HEIGHT)?;
        let elapsed_us = start.elapsed().as_secs_f64() * 1_000_000.0;
        if frame >= warmup {
            samples.push(elapsed_us);
        }
    }
    samples.sort_by(f64::total_cmp);
    Ok(Timing { median_us: percentile(&samples, 0.5), p95_us: percentile(&samples, 0.95) })
}

fn checksum(scene: &Scene) -> Result<u64, String> {
    let mut hash = FNV_OFFSET_BASIS;
    for frame in CHECKSUM_FRAMES {
        scene.update(frame)?;
        let image = scene.root.snapshot(WIDTH, HEIGHT, 1.0)?;
        if let Some(err) = scene.root.errors().into_iter().next() {
            return Err(err);
        }
        for byte in read_pixels(&image.0)? {
            hash = (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
        }
    }
    Ok(hash)
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

#[test]
fn scene_benchmark_checksum_is_deterministic() {
    let scene_a = build_scene(32, 8, 2);
    let scene_b = build_scene(32, 8, 2);
    measure(&scene_a, 10).unwrap();
    let sum_a = checksum(&scene_a).unwrap();
    let sum_b = checksum(&scene_b).unwrap();
    assert_ne!(sum_a, 0);
    assert_eq!(sum_a, sum_b);

    let cached_a = build_cached_scene();
    let cached_b = build_cached_scene();
    for frame in CHECKSUM_FRAMES {
        cached_a.update(frame).unwrap();
        cached_a.root.picture(WIDTH, HEIGHT).unwrap();
    }
    let cached_sum_a = checksum(&cached_a).unwrap();
    let cached_sum_b = checksum(&cached_b).unwrap();
    assert_ne!(cached_sum_a, 0);
    assert_eq!(cached_sum_a, cached_sum_b);

    let grouped_a = build_grouped_static_scene(4, 8);
    let grouped_b = build_grouped_static_scene(4, 8);
    measure(&grouped_a, 10).unwrap();
    let grouped_sum_a = checksum(&grouped_a).unwrap();
    let grouped_sum_b = checksum(&grouped_b).unwrap();
    assert_ne!(grouped_sum_a, 0);
    assert_eq!(grouped_sum_a, grouped_sum_b);
}

#[test]
#[ignore]
fn recorder_benchmark() {
    let nodes = env_usize("NSH_BENCH_NODES", 1000);
    let animated = env_usize("NSH_BENCH_ANIMATED", 100);
    let frames = env_usize("NSH_BENCH_FRAMES", 500).max(1);

    let scene = build_scene(nodes, animated, 1);
    let timing = measure(&scene, frames).unwrap();
    let sum = checksum(&scene).unwrap();
    println!("Animated scene: {nodes} nodes, {animated} animated props, {frames} frames");
    println!("  picture  {:9.1} us median  {:9.1} us p95", timing.median_us, timing.p95_us);
    println!("  checksum {sum:016x}");

    println!("\nStatic work: 1 animated prop among N nodes, effects=0 vs effects=2");
    for count in [250, 500, 1000, 2000] {
        let plain = build_scene(count, 1, 0);
        let effects = build_scene(count, 1, 2);
        let plain_timing = measure(&plain, 100).unwrap();
        let effects_timing = measure(&effects, 100).unwrap();
        let effects_sum = checksum(&effects).unwrap();
        println!(
            "  N = {count:4}  picture  {:7.1} us median ({:7.1} us p95) without  \
             {:7.1} us median ({:7.1} us p95) with  checksum {effects_sum:016x}",
            plain_timing.median_us, plain_timing.p95_us, effects_timing.median_us, effects_timing.p95_us
        );
    }

    let cached = build_cached_scene();
    let cached_timing = measure(&cached, 200).unwrap();
    let cached_sum = checksum(&cached).unwrap();
    println!("\nCached primitives: 200 frames");
    println!("  picture  {:9.1} us median  {:9.1} us p95", cached_timing.median_us, cached_timing.p95_us);
    println!("  checksum {cached_sum:016x}");

    let grouped = build_grouped_static_scene(8, 12);
    crate::scene::reset_subtree_cache_stats();
    let grouped_timing = measure(&grouped, 200).unwrap();
    let (hits, misses, bytes) = crate::scene::subtree_cache_stats();
    let grouped_sum = checksum(&grouped).unwrap();
    println!("\nGrouped static subtrees: 8x12 static + 1 animated sibling, 200 frames");
    println!("  picture  {:9.1} us median  {:9.1} us p95", grouped_timing.median_us, grouped_timing.p95_us);
    println!("  cache    {hits} hits  {misses} misses  {bytes} bytes");
    println!("  checksum {grouped_sum:016x}");
}
