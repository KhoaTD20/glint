//! How busy this PC is, at the foot of the sidebar over Plugins, Themes and Settings: a line each for the processor, the
//! memory and the graphics card's memory, with how much of it is in use.
//!
//! They are read off the UI thread, every other second and only while the window is there to be seen, and drawn again
//! only when a number has changed. Hidden (*Hide from sidebar*, Edit sidebar), nothing is read. In a sidebar that opens
//! on hover the strip has the pictures, which turn red as the bars do.

use super::draw::tooltip_of;
use super::{Sidebar, row_pad};
use crate::components::slim::{Along, Slim};
use crate::core_bridge;
use crate::kit::prelude::*;
use crate::kit::{CapacityTone, capacity_bar, is_nearly_full};
use crate::{state, t, theme};
use glint_model::format::format_size;
use glint_model::sidebar::SidebarPart;
use glint_win::load::{self, GraphicsMemory, Memory, ProcessorTimes};
use std::time::Duration;

/// What the lines are called together, in Edit sidebar.
pub(super) const TITLE: &str = glint_model::english!("PC status");

/// The time between two readings.
const EVERY: Duration = Duration::from_secs(2);
/// Behind other windows it is read once in so many times.
const BEHIND: u32 = 3;

/// A line as it lies in the sidebar, as the foot's buttons do.
pub(super) const ALONG: Along = Along {
    start: 2.,
    icon: 4.5,
    gap: 2.,
    end: 2.,
};

/// How busy the PC was when it was last read. None is what isn't known: the processor at the first reading, and the
/// graphics memory on a PC without a graphics card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Reading {
    /// The processors, in whole percent.
    pub(super) processor: Option<u8>,
    pub(super) memory: Option<Memory>,
    pub(super) graphics: Option<Memory>,
}

impl Reading {
    /// The numbers that are drawn.
    fn drawn(&self) -> [Option<u8>; 3] {
        [
            self.processor,
            self.memory.map(Memory::percent),
            self.graphics.map(Memory::percent),
        ]
    }
}

/// Reads how busy the PC is. It waits for Windows, so never on the UI thread.
#[derive(Default)]
struct Reader {
    before: Option<ProcessorTimes>,
    graphics: Graphics,
}

/// The graphics card's memory: looked for at the first reading, and not again where there is none.
#[derive(Default)]
enum Graphics {
    #[default]
    NotAsked,
    Known(GraphicsMemory),
    Missing,
}

impl Reader {
    fn read(&mut self) -> Reading {
        let now = ProcessorTimes::now().ok();
        let processor = now.zip(self.before).and_then(|(now, before)| now.busy_since(before));
        self.before = now;
        if matches!(self.graphics, Graphics::NotAsked) {
            self.graphics = match GraphicsMemory::new() {
                Ok(Some(graphics)) => Graphics::Known(graphics),
                Ok(None) | Err(_) => Graphics::Missing,
            };
        }
        let graphics = match &mut self.graphics {
            Graphics::Known(graphics) => graphics.read().ok(),
            Graphics::NotAsked | Graphics::Missing => None,
        };
        Reading {
            processor,
            memory: load::memory().ok(),
            graphics,
        }
    }
}

/// The lines that say how busy this PC is, for the sidebar they stand in.
pub struct Meters {
    sidebar: Entity<Sidebar>,
    reading: Reading,
    /// Reads until the view is gone. None before [`Meters::start`].
    turns: Option<Task<()>>,
}

impl Meters {
    /// The lines at the foot of `sidebar`, which say nothing before they are started.
    pub fn new(sidebar: &Entity<Sidebar>, cx: &mut Context<Self>) -> Self {
        cx.observe(sidebar, |_, _, cx| cx.notify()).detach();
        Self {
            sidebar: sidebar.clone(),
            reading: Reading::default(),
            turns: None,
        }
    }

    /// Begins to read, for as long as `window` is there.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.turns.is_some() {
            return;
        }
        self.turns = Some(cx.spawn_in(window, async move |this, cx| {
            let mut reader = Reader::default();
            let mut turn = 0_u32;
            loop {
                let Ok(wanted) = this.update_in(cx, |this, window, cx| {
                    this.is_wanted(cx) && (is_in_front(window) || turn.is_multiple_of(BEHIND)) && is_seen(window)
                }) else {
                    return;
                };
                turn = turn.wrapping_add(1);
                if wanted {
                    let reading;
                    (reader, reading) = cx
                        .background_spawn(async move {
                            let reading = reader.read();
                            (reader, reading)
                        })
                        .await;
                    if this.update(cx, |this, cx| this.take(reading, cx)).is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(EVERY).await;
            }
        }));
    }

    /// Whether the lines are in the sidebar.
    fn is_wanted(&self, cx: &App) -> bool {
        !self.sidebar.read(cx).is_edited() && !SidebarPart::Meters.is_hidden(&state::settings(cx).sidebar_hidden)
    }

    /// Has `reading` be what the lines say.
    pub(super) fn take(&mut self, reading: Reading, cx: &mut Context<Self>) {
        let changed = reading.drawn() != self.reading.drawn();
        self.reading = reading;
        if changed {
            cx.notify();
        }
    }

    /// A line: `name`, a bar and the percent of `used` that is in use, with `detail` in its tooltip.
    fn line(&self, line: Line, slim: Option<Slim>, t: &theme::Tokens, cx: &App) -> AnyElement {
        let Line {
            id,
            name,
            sign,
            percent,
            detail,
        } = line;
        let said: SharedString = percent.map_or_else(|| "–".into(), |percent| format!("{percent}%").into());
        let free = u64::from(100_u8.saturating_sub(percent.unwrap_or(0)));
        let full = is_nearly_full(100, free);
        let detail = detail.unwrap_or_else(|| said.to_string());
        let row = row_start()
            .id(id)
            .role(Role::Group)
            .aria_label(format!("{name} {said}"))
            .aria_description(detail.clone())
            .test_support()
            .w_full()
            .py(row_pad())
            .border_1()
            .border_color(transparent_black())
            .text_size(theme::size::XS)
            .text_color(t.muted_foreground)
            .tooltip(tooltip_of(name.clone(), &detail));
        let words = [
            div().flex_none().w(space(9.)).child(name).into_any_element(),
            div()
                .flex_1()
                .min_w_0()
                .children(capacity_bar(100, free, space(1.), CapacityTone::Accent, cx))
                .into_any_element(),
            div()
                .flex_none()
                .w(space(8.))
                .text_end()
                .when(full, |said| said.text_color(t.destructive))
                .child(said)
                .into_any_element(),
        ];
        let tint = if full { t.destructive } else { t.muted_foreground };
        let picture = picture(sign, t).text_color(tint);
        let row = ALONG.lay(row, slim, picture, words, cx);
        match slim {
            Some(slim) => slim.narrow(row, cx).into_any_element(),
            None => row.into_any_element(),
        }
    }
}

/// What a line says.
struct Line {
    id: &'static str,
    name: SharedString,
    sign: IconName,
    percent: Option<u8>,
    /// How much is in use of how much there is.
    detail: Option<String>,
}

impl Line {
    fn of_memory(id: &'static str, name: SharedString, sign: IconName, memory: Option<Memory>) -> Self {
        let in_use = |memory: Memory| {
            t!(
                "{used} of {total} in use",
                used = format_size(memory.used),
                total = format_size(memory.total)
            )
        };
        Self {
            id,
            name,
            sign,
            percent: memory.map(Memory::percent),
            detail: memory.map(in_use).map(String::from),
        }
    }
}

/// The picture before a line.
pub(super) fn picture(sign: IconName, t: &theme::Tokens) -> Div {
    div()
        .flex_none()
        .size(space(4.5))
        .flex()
        .items_center()
        .justify_center()
        .text_color(t.muted_foreground)
        .child(icon(sign).size_4())
}

/// Whether `window` is the one that is worked in.
fn is_in_front(window: &Window) -> bool {
    window.is_window_active()
}

/// Whether `window` is on the screen: not in the tray, and not minimized.
fn is_seen(window: &Window) -> bool {
    core_bridge::hwnd_of(window).is_none_or(|window| window.is_visible() && !window.is_minimized())
}

impl Render for Meters {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_wanted(cx) {
            return div().into_any_element();
        }
        let t = theme::tokens(cx).clone();
        let slim = self.sidebar.read(cx).slim().get();
        let Reading {
            processor,
            memory,
            graphics,
        } = self.reading;
        let lines = [
            Some(Line {
                id: "meter-cpu",
                // For translators: the processor, in the sidebar's list of how busy the PC is. There is room for about
                // five letters.
                name: t!("CPU"),
                sign: IconName::Cpu,
                percent: processor,
                detail: None,
            }),
            // For translators: the PC's memory, beside CPU and VRAM. There is room for about five letters.
            Some(Line::of_memory("meter-ram", t!("RAM"), IconName::MemoryStick, memory)),
            // For translators: the graphics card's memory, beside CPU and RAM. There is room for about five letters.
            graphics.map(|graphics| Line::of_memory("meter-vram", t!("VRAM"), IconName::Monitor, Some(graphics))),
        ];
        let lines = lines.into_iter().flatten().map(|line| self.line(line, slim, &t, cx));
        let inner = col()
            .id("sidebar-meters")
            .role(Role::Group)
            .aria_label(t!(TITLE))
            .test_support()
            .w_full()
            .pt(space(1.))
            .mt(space(0.5))
            .when(slim.is_none(), |inner| inner.border_t_1().border_color(t.stroke))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    cx.stop_propagation();
                    let at = event.position;
                    this.sidebar
                        .update(cx, |sidebar, cx| sidebar.open_meters_menu(at, window, cx));
                }),
            )
            .children(lines);
        div().flex_none().w_full().px(space(2.)).child(inner).into_any_element()
    }
}
