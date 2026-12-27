//! The lines that say how busy the PC is: what they say, that hiding them takes them away, and that they lie the same way
//! round as the rest of the sidebar.

use super::*;
use crate::components::sidebar::meters::{Meters, Reading};
use glint_win::load::Memory;

const GB: u64 = 1 << 30;

/// The meters of the sidebar of `w`, in a window of their own.
fn meters_of(cx: &mut TestAppContext, w: &World) -> (VisualTestContext, Entity<Meters>) {
    let sidebar = w.sidebar.clone();
    testing::open_window(cx, |_, cx| cx.new(|cx| Meters::new(&sidebar, cx)))
}

/// 37% of the processors, 8 of 16 GB, and 11 of 12 GB on the graphics card.
fn busy() -> Reading {
    Reading {
        processor: Some(37),
        memory: Some(Memory {
            used: 8 * GB,
            total: 16 * GB,
        }),
        graphics: Some(Memory {
            used: 11 * GB,
            total: 12 * GB,
        }),
    }
}

fn read(cx: &mut VisualTestContext, meters: &Entity<Meters>, reading: Reading) {
    meters.update(cx, |meters, cx| meters.take(reading, cx));
    cx.run_until_parked();
}

fn is_there(cx: &mut VisualTestContext, name: &'static str) -> bool {
    testing::element(cx, name).is_some()
}

#[gpui_kit::test]
fn the_meters_say_how_much_is_in_use_and_of_how_much(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let w = world(cx);
    let (mut visual, meters) = meters_of(cx, &w);
    // Before the first reading, and on a PC without a graphics card.
    assert!(is_there(&mut visual, "CPU –") && is_there(&mut visual, "RAM –"));
    assert!(!testing::has_id(&mut visual, "meter-vram"));
    read(&mut visual, &meters, busy());
    for name in ["CPU 37%", "RAM 50%", "VRAM 92%"] {
        assert!(is_there(&mut visual, name), "{name}");
    }
    let line = testing::by_id(&mut visual, "meter-vram");
    let detail = line.description().unwrap_or_default();
    assert!(
        detail.contains("11") && detail.contains("12") && detail.contains("in use"),
        "{detail}"
    );
}

#[gpui_kit::test]
fn hidden_from_the_sidebar_the_meters_are_gone_until_they_are_shown_again(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let w = world(cx);
    let (mut visual, meters) = meters_of(cx, &w);
    read(&mut visual, &meters, busy());
    visual.update(|_, cx| state::update(cx, |s| s.sidebar_hidden = vec!["meters".into()]));
    visual.run_until_parked();
    assert!(!is_there(&mut visual, "CPU 37%"));
    visual.update(|_, cx| state::update(cx, |s| s.sidebar_hidden.clear()));
    visual.run_until_parked();
    assert!(is_there(&mut visual, "CPU 37%"));
}

#[gpui_kit::test]
fn the_menu_of_the_meters_hides_them(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let mut w = world(cx);
    let at = point(px(20.), px(20.));
    let sidebar = w.sidebar.clone();
    w.cx.update(|window, cx| sidebar.update(cx, |sidebar, cx| sidebar.open_meters_menu(at, window, cx)));
    w.frame();
    assert!(w.has("Hide from sidebar"));
    w.choose("Hide from sidebar");
    assert_eq!(w.hidden(), ["meters"]);
}
