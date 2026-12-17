//! Lesson 4 under the viewer's item budget, through the public viewport
//! queries: selectable shapes, labels, clicks and the RC heatmap match the
//! unbudgeted query.

use crate::lab::{LessonPayload, load_lesson};
use crate::phys::hier::VIEWPORT_ITEM_BUDGET;
use crate::phys::spef::apply_layout_rc_overlay;
use crate::phys::{PhysGeom, PhysShape};
use crate::scene::{Aabb, LayerId, Primitive, Scene, SceneItem};

fn kept_by(s: &Scene, keep: fn(&SceneItem) -> bool) -> Vec<SceneItem> {
    s.items.iter().filter(|i| keep(i)).cloned().collect()
}

fn selectable(i: &SceneItem) -> bool {
    i.design_ref.is_some()
}

fn label(i: &SceneItem) -> bool {
    matches!(i.primitive, Primitive::Label { .. })
}

/// Items the budget may drop.
fn dropped(i: &SceneItem) -> bool {
    i.design_ref.is_none() && !label(i)
}

#[test]
fn budgeted_query_never_drops_selectable_refs_or_rc_targets() {
    let loaded = load_lesson(4).unwrap();
    let LessonPayload::Layout { phys, rtl } = loaded.payload else {
        panic!("lesson 4 is a layout");
    };
    let (mut chip, xprobe) = (*phys, rtl.map(|(_, x)| x));
    let spef = loaded.options.spef.unwrap();
    // 300 x 240 unselectable squares over the whole die, more than the budget.
    let die = chip.cells[chip.top_cell].local_bbox;
    let (dx, dy) = (die.width() / 300.0, die.height() / 240.0);
    let side = dx.min(dy) / 2.0;
    let layer = chip.layers.iter().find(|l| l.visible).unwrap().id;
    let top = chip.top_cell;
    for i in 0..300 * 240 {
        let x = die.min_x + f64::from(i % 300) * dx;
        let y = die.min_y + f64::from(i / 300) * dy;
        chip.cells[top].push_shape(PhysShape {
            layer,
            ref_id: None,
            geom: PhysGeom::Rect(Aabb::new(x, y, x + side, y + side)),
        });
    }
    chip.build_cell_index(top);
    let zoom = 1.0 / side;
    let xprobe = xprobe.as_ref();
    let all = chip.query_viewport(chip.bounds, zoom, None, xprobe);
    let mut kept = Scene::empty();
    let max = VIEWPORT_ITEM_BUDGET;
    chip.query_viewport_budgeted_into(chip.bounds, zoom, None, xprobe, max, &mut kept);
    assert!(kept_by(&kept, dropped).len() <= VIEWPORT_ITEM_BUDGET);
    assert!(kept_by(&all, dropped).len() > VIEWPORT_ITEM_BUDGET);
    let targets = kept_by(&all, selectable);
    assert!(targets.len() > 100, "{} selectable", targets.len());
    assert_eq!(kept_by(&kept, selectable), targets);
    assert_eq!(kept_by(&kept, label), kept_by(&all, label));
    // The kept items appear in the full query in the same order.
    let mut rest = all.items.iter();
    assert!(kept.items.iter().all(|a| rest.any(|b| a == b)));
    // Clicks, and so `n` / `N` over the same hits, pick the same item.
    let step = targets.len() / 64 + 1;
    for t in targets.iter().step_by(step) {
        let at = t.bounds().center();
        assert_eq!(kept.hit_test(at, 0.5), all.hit_test(at, 0.5));
    }
    // The RC heatmap colours the same wires.
    let rc = |mut s: Scene| -> Vec<SceneItem> {
        apply_layout_rc_overlay(&mut s, &chip, xprobe, &spef);
        s.items.retain(|i| i.layer == LayerId::PARASITIC_RC);
        s.items
    };
    let heat = rc(all);
    assert!(!heat.is_empty());
    assert_eq!(rc(kept), heat);
}
