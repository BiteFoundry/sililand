use sililand::ir::{GateKind, ModuleId};
use sililand::scene::{
    Aabb, Anchor, Layer, LayerId, MarkerKind, Point, Primitive, Rgba, Scene, SceneItem, SymbolData,
};

const C: Rgba = Rgba::rgb(1, 2, 3);
const ALL: Aabb = Aabb::new(-1e9, -1e9, 1e9, 1e9);

fn layer(id: u32, z_order: i32, visible: bool) -> Layer {
    Layer {
        id: LayerId(id),
        name: "L".into(),
        z_order,
        visible,
        color: C,
        opacity: 255,
    }
}

fn item(layer: u32, primitive: Primitive) -> SceneItem {
    SceneItem {
        layer: LayerId(layer),
        design_ref: None,
        primitive,
    }
}

fn rect(layer: u32, x0: f64, y0: f64, x1: f64, y1: f64) -> SceneItem {
    item(
        layer,
        Primitive::Rect {
            min: Point::new(x0, y0),
            max: Point::new(x1, y1),
            fill: None,
            stroke: C,
            double_border: false,
        },
    )
}

fn symbol(layer: u32, x0: f64, y0: f64, x1: f64, y1: f64) -> SceneItem {
    item(
        layer,
        Primitive::Symbol(Box::new(SymbolData {
            min: Point::new(x0, y0),
            max: Point::new(x1, y1),
            kind: GateKind::And,
            pin_ys_left: vec![y0],
            pin_ys_right: vec![y1],
            stroke: C,
            fill: None,
        })),
    )
}

fn path(layer: u32, pts: &[(f64, f64)], polygon: bool) -> SceneItem {
    let points = pts.iter().map(|&(x, y)| Point::new(x, y)).collect();
    item(
        layer,
        if polygon {
            Primitive::Polygon {
                points,
                fill: None,
                stroke: C,
            }
        } else {
            Primitive::Polyline {
                points,
                is_bus: false,
                stroke: C,
            }
        },
    )
}

fn label(layer: u32, x: f64, y: f64, text: &str, anchor: Anchor) -> SceneItem {
    item(
        layer,
        Primitive::Label {
            pos: Point::new(x, y),
            text: text.into(),
            anchor,
            color: C,
        },
    )
}

fn marker(layer: u32, x: f64, y: f64) -> SceneItem {
    item(
        layer,
        Primitive::Marker {
            pos: Point::new(x, y),
            kind: MarkerKind::Via,
            color: C,
        },
    )
}

/// A unit rect per entry of `layers_of_items`, all inside [`ALL`].
fn scene(layers: Vec<Layer>, layers_of_items: &[u32]) -> Scene {
    let mut scene = Scene::new(ModuleId(0), "order");
    scene.layers = layers;
    for (i, &l) in layers_of_items.iter().enumerate() {
        scene.push(rect(l, i as f64, 0.0, i as f64 + 1.0, 1.0));
    }
    scene
}

/// The pre-V1 behaviour: first layer with an id wins, unlisted ids are
/// visible at z 0, `bounds().intersects`, stable sort by z.
fn oracle(scene: &Scene, view: Aabb) -> Vec<(i32, usize)> {
    let mut v: Vec<(i32, usize)> = scene
        .items
        .iter()
        .enumerate()
        .filter(|(_, it)| scene.layer_visible(it.layer) && it.bounds().intersects(view))
        .map(|(i, it)| (scene.layer(it.layer).map_or(0, |l| l.z_order), i))
        .collect();
    v.sort_by_key(|&(z, _)| z);
    v
}

fn check(scene: &Scene, view: Aabb) -> Vec<(i32, usize)> {
    for it in &scene.items {
        assert_eq!(
            it.intersects_aabb(view),
            it.bounds().intersects(view),
            "{it:?} in {view:?}"
        );
    }
    let mut out = Vec::new();
    scene.visible_items_into(view, &mut out);
    assert_eq!(out, oracle(scene, view));
    out
}

fn schematic(layers_of_items: &[u32]) -> Scene {
    scene(Layer::default_schematic_layers(), layers_of_items)
}

#[test]
fn sorted_input_keeps_index_order() {
    let s = schematic(&[0, 0, 1, 2, 2, 3, 4]);
    let out = check(&s, ALL);
    assert_eq!(
        out,
        [
            (10, 0),
            (10, 1),
            (20, 2),
            (30, 3),
            (30, 4),
            (40, 5),
            (50, 6)
        ]
    );
}

#[test]
fn reverse_sorted_input_is_reordered() {
    let s = schematic(&[4, 3, 2, 1, 0]);
    let out = check(&s, ALL);
    assert_eq!(out, [(10, 4), (20, 3), (30, 2), (40, 1), (50, 0)]);
}

#[test]
fn interleaved_input_is_stable() {
    let s = schematic(&[2, 0, 2, 1, 0, 2, 4, 0]);
    let out = check(&s, ALL);
    assert_eq!(
        out,
        [
            (10, 1),
            (10, 4),
            (10, 7),
            (20, 3),
            (30, 0),
            (30, 2),
            (30, 5),
            (50, 6)
        ]
    );
}

#[test]
fn equal_z_orders_share_a_bucket_in_index_order() {
    let layers = vec![layer(0, 5, true), layer(1, 5, true), layer(2, 1, true)];
    let s = scene(layers, &[0, 1, 2, 0, 1, 2]);
    let out = check(&s, ALL);
    assert_eq!(out, [(1, 2), (1, 5), (5, 0), (5, 1), (5, 3), (5, 4)]);
}

#[test]
fn unlisted_layers_sort_at_the_rank_of_z_zero() {
    // Ids 1..=4 and 6 are holes in the lookup table; 99 is past its end.
    let layers = vec![layer(0, 9, true), layer(5, -5, true), layer(7, 3, true)];
    let s = scene(layers, &[7, 2, 0, 5, 99, 3, 6]);
    let out = check(&s, ALL);
    assert_eq!(
        out,
        [(-5, 3), (0, 1), (0, 4), (0, 5), (0, 6), (3, 0), (9, 2)]
    );
}

#[test]
fn duplicate_layer_ids_use_the_first_layer() {
    let layers = vec![
        layer(1, 50, true),
        layer(1, -50, false),
        layer(0, 10, true),
        layer(2, -1, false),
        layer(2, -9, true),
    ];
    let s = scene(layers, &[1, 0, 1, 2]);
    let out = check(&s, ALL);
    assert_eq!(out, [(10, 1), (50, 0), (50, 2)]);
}

#[test]
fn more_than_64_distinct_z_orders() {
    // 37 is coprime to 200, so the 200 z-orders are distinct and shuffled.
    let layers = (0..200)
        .map(|i| layer(i, (i as i32 * 37) % 200 - 100, i % 7 != 3))
        .collect();
    let ids: Vec<u32> = (0..600).rev().map(|i| i % 200).chain([1000, 250]).collect();
    let s = scene(layers, &ids);
    let out = check(&s, ALL);
    // 29 of the 200 layers are hidden; ids 1000 and 250 are unlisted.
    assert_eq!(out.len(), (200 - 29) * 3 + 2);
    assert!(out.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn distinct_z_orders_beyond_u16_ranks() {
    // A rank truncated to u16 would put z 65_536.. in the buckets of z 0...
    let layers = (0..66_000).map(|i| layer(i, i as i32 + 1, true)).collect();
    let s = scene(layers, &[65_999, 65_536, 0, 1, 70_000, 65_537]);
    let out = check(&s, ALL);
    assert_eq!(
        out,
        [
            (0, 4),
            (1, 2),
            (2, 3),
            (65_537, 1),
            (65_538, 5),
            (66_000, 0)
        ]
    );
}

#[test]
fn direct_mutation_between_calls_is_seen() {
    let mut s = schematic(&[0, 1, 2, 3, 4]);
    let mut out = Vec::new();
    s.visible_items_into(ALL, &mut out);
    assert_eq!(out, oracle(&s, ALL));

    s.layers[0].z_order = 100;
    s.visible_items_into(ALL, &mut out);
    assert_eq!(out, oracle(&s, ALL));
    assert_eq!(out.last(), Some(&(100, 0)));

    s.layers[2].visible = false;
    s.items.push(rect(1, 0.0, 0.0, 1.0, 1.0));
    s.items.insert(0, rect(42, 0.0, 0.0, 1.0, 1.0));
    s.visible_items_into(ALL, &mut out);
    assert_eq!(out, oracle(&s, ALL));

    s.layers.push(layer(9, -1, true));
    s.layers.insert(0, layer(4, -7, true));
    s.items.push(rect(9, 0.0, 0.0, 1.0, 1.0));
    s.visible_items_into(ALL, &mut out);
    assert_eq!(out, oracle(&s, ALL));
    assert_eq!(out[0].0, -7);
}

#[test]
fn unsorted_frame_keeps_the_out_allocation() {
    let s = schematic(&[4, 3, 2, 1, 0, 4, 3, 2, 1, 0]);
    let mut out: Vec<(i32, usize)> = Vec::with_capacity(32);
    for _ in 0..2 {
        let (ptr, cap) = (out.as_ptr(), out.capacity());
        s.visible_items_into(ALL, &mut out);
        assert_eq!((out.as_ptr(), out.capacity()), (ptr, cap));
        assert_eq!(out, oracle(&s, ALL));
        assert_eq!(out[0], (10, 4));
    }
}

#[test]
fn reversed_rect_and_symbol_hit_a_narrow_view_inside() {
    let layers = Layer::default_schematic_layers();
    let mut s = scene(layers, &[]);
    s.push(rect(1, 12.0, 6.0, 2.0, 1.0));
    s.push(symbol(0, 12.0, 6.0, 2.0, 1.0));
    let inside = Aabb::new(4.0, 2.0, 5.0, 3.0);
    assert_eq!(check(&s, inside), [(10, 1), (20, 0)]);
    assert!(check(&s, Aabb::new(13.0, 2.0, 14.0, 3.0)).is_empty());
}

#[test]
fn paths_match_their_bounds() {
    let nan = f64::NAN;
    let items = [
        path(0, &[], true),
        path(0, &[], false),
        path(0, &[(0.5, 0.5), (3.0, 3.0), (3.0, 0.0)], true),
        path(0, &[(-10.0, 0.5), (10.0, 0.5)], false),
        path(
            0,
            &[(-10.0, -10.0), (10.0, -10.0), (10.0, 10.0), (-10.0, 10.0)],
            true,
        ),
        path(0, &[(20.0, 20.0), (21.0, 20.0), (21.0, 21.0)], true),
        path(0, &[(nan, 0.5), (0.5, nan), (3.0, 3.0)], true),
        path(0, &[(nan, nan), (0.5, 0.5)], false),
        path(0, &[(0.5, 0.5), (nan, nan)], false),
        path(0, &[(nan, nan), (nan, nan)], true),
        marker(0, 0.5, 0.5),
    ];
    let mut s = schematic(&[]);
    for it in items {
        s.push(it);
    }
    let views = [
        Aabb::new(0.0, 0.0, 1.0, 1.0),
        Aabb::new(-0.5, -0.5, 0.4, 0.4),
        Aabb::new(5.0, 5.0, 6.0, 6.0),
        Aabb::new(2.5, 2.5, 3.5, 3.5),
    ];
    let idx = |v: Aabb| -> Vec<usize> { check(&s, v).into_iter().map(|(_, i)| i).collect() };
    // An empty path is the origin box, which touches a view at the corner.
    assert_eq!(idx(views[0]), [0, 1, 2, 3, 4, 6, 7, 8, 10]);
    assert_eq!(idx(views[1]), [0, 1, 4]);
    assert_eq!(idx(views[2]), [4]);
    assert_eq!(idx(views[3]), [2, 4, 6]);
}

#[test]
fn labels_measure_chars_not_bytes() {
    let mut s = schematic(&[]);
    s.push(label(4, 0.0, 0.0, "한글", Anchor::Left)); // [0, 2]
    s.push(label(4, 0.0, 0.0, "abcdef", Anchor::Left)); // [0, 6]
    s.push(label(4, 0.0, 0.0, "한글", Anchor::Right)); // [-2, 0]
    s.push(label(4, 10.0, 0.0, "Aé한글", Anchor::Center)); // [8, 12]
    s.push(label(4, 0.0, 4.0, "한글", Anchor::Left)); // row [4, 5]
    let idx = |v: Aabb| -> Vec<usize> { check(&s, v).into_iter().map(|(_, i)| i).collect() };
    assert_eq!(idx(Aabb::new(3.0, 0.0, 4.0, 1.0)), [1]);
    assert_eq!(idx(Aabb::new(1.5, 0.0, 2.0, 1.0)), [0, 1]);
    assert_eq!(idx(Aabb::new(-3.0, 0.0, -2.5, 1.0)), Vec::<usize>::new());
    assert_eq!(idx(Aabb::new(-2.0, 0.0, -1.5, 1.0)), [2]);
    assert_eq!(idx(Aabb::new(12.0, 0.0, 13.0, 0.5)), [3]);
    assert_eq!(idx(Aabb::new(0.0, 5.0, 1.0, 6.0)), [4]);
    assert_eq!(idx(Aabb::new(0.0, 2.0, 9.0, 3.0)), Vec::<usize>::new());
}

#[test]
fn random_scenes_match_the_oracle() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    for _ in 0..300 {
        let layers = (0..next(12))
            .map(|_| layer(next(16) as u32, next(9) as i32 - 4, next(5) != 0))
            .collect();
        let mut s = scene(layers, &[]);
        for _ in 0..next(40) {
            let l = next(20) as u32;
            let (x, y) = (next(20) as f64 - 10.0, next(20) as f64 - 10.0);
            let (w, h) = (next(7) as f64 - 3.0, next(7) as f64 - 3.0);
            s.items.push(match next(6) {
                0 => rect(l, x, y, x + w, y + h),
                1 => symbol(l, x, y, x + w, y + h),
                2 => path(l, &[(x, y), (x + w, y + h), (x - h, y + w)], true),
                3 => path(l, &[(x, y), (x + w, y - h)], false),
                4 => label(
                    l,
                    x,
                    y,
                    ["a", "한글", "net_42"][next(3) as usize],
                    Anchor::Center,
                ),
                _ => marker(l, x, y),
            });
        }
        let (x, y) = (next(20) as f64 - 10.0, next(20) as f64 - 10.0);
        check(&s, Aabb::new(x, y, x + next(8) as f64, y + next(8) as f64));
    }
}
