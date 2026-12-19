//! The F10 settings: what they show, how they are drawn, and what lies
//! under the pointer. What a setting means and does is the owner's.

use crate::canvas::Picture;
use crate::geometry::{Point, Size};
use crate::theme::Theme;
use crate::{KeyHint, Limiter, Vram};

mod draw;
mod layout;
#[cfg(test)]
mod tests;

/// The panel's size; it is always the same.
pub const SIZE: Size = Size::new(1060.0, 630.0);

/// The few words the panel draws itself, in the menu's language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labels {
    pub close: String,
    pub vram_in_use: String,
    pub reset: String,
}

impl Default for Labels {
    /// In the overlays' language ([`crate::lang`]).
    fn default() -> Self {
        use crate::lang::tr;
        Self { close: tr("Close").into(), vram_in_use: tr("VRAM in use").into(), reset: tr("Reset to default").into() }
    }
}

static LABELS: std::sync::OnceLock<Labels> = std::sync::OnceLock::new();

/// Sets the panel's own words once, before it is first drawn; false if
/// they were set (or used) already.
pub fn set_labels(labels: Labels) -> bool {
    LABELS.set(labels).is_ok()
}

pub(crate) fn labels() -> &'static Labels {
    LABELS.get_or_init(Labels::default)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsView {
    pub version: String,
    pub tabs: Vec<String>,
    pub tab: usize,
    pub limiter: Option<Limiter>,
    pub fps: Option<f32>,
    pub vram: Option<Vram>,
    pub rows: Vec<Row>,
    /// The index in `rows` of the selected setting.
    pub selected: usize,
    /// How far the list is scrolled, in design units.
    pub scroll: f32,
    pub info: Info,
    /// What just happened: "Upscaling mode: Balanced".
    pub status: Option<Status>,
    pub hints: Vec<KeyHint>,
    /// What the pointer is on, to light it.
    pub hover: Option<Target>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    /// `major` starts a part of the page, with a line above.
    Heading { title: String, note: Option<String>, major: bool },
    Setting(Setting),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub label: String,
    pub control: Control,
    /// Differs from its default.
    pub changed: bool,
    /// "Next start", "Environment".
    pub tag: Option<Tag>,
}

/// A short note beside a setting's label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub text: String,
    /// The choice does not do what it says, shown in the warning colour.
    pub warn: bool,
}

impl From<&str> for Tag {
    fn from(text: &str) -> Self {
        Tag { text: text.into(), warn: false }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    Stepper { value: String, index: usize, count: usize },
    Switch(bool),
    Slider { value: String, fraction: f32 },
    Key { text: String, listening: bool },
    Button(String),
    /// Shown, not changeable here.
    Fixed(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Info {
    pub title: String,
    /// What to do about a choice that does not work, above the description.
    pub notice: Option<String>,
    pub about: String,
    /// "Applies" "Now", "Default" "On".
    pub facts: Vec<(String, String)>,
    /// Offers "Reset to default".
    pub reset: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    /// Something went wrong.
    pub problem: bool,
}

/// What the pointer is on. Rows are indices in [`SettingsView::rows`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Tab(usize),
    Close,
    /// A setting's row, beside its control.
    Row(usize),
    Previous(usize),
    Next(usize),
    Switch(usize),
    /// A slider, and the fraction the pointer means.
    Slider(usize, f32),
    /// A key binding or a button.
    Press(usize),
    Reset,
    /// The scroll bar, and the scroll the pointer means.
    Scrollbar(f32),
}

impl SettingsView {
    pub fn draw(&self, theme: &Theme, scale: f32) -> Picture {
        self.draw_with_opacity(theme, scale, 100)
    }

    pub fn draw_with_opacity(&self, theme: &Theme, scale: f32, opacity: u32) -> Picture {
        draw::panel(self, theme, scale, opacity)
    }

    /// What is at `at`, in design units from the panel's top left corner.
    pub fn target(&self, at: Point) -> Option<Target> {
        layout::target(self, at)
    }

    /// The fraction a pointer at `at` means on the slider of `row`, also
    /// when it has left the row during a drag.
    pub fn slider_fraction(&self, row: usize, at: Point) -> f32 {
        match self.rows.get(row) {
            Some(Row::Setting(setting)) if matches!(setting.control, Control::Slider { .. }) => {
                crate::widgets::slider_fraction(layout::control_rect(&setting.control, at.y), at.x)
            }
            _ => 0.0,
        }
    }

    /// The scroll a pointer at `at` means while the scroll bar is dragged.
    pub fn scroll_at(&self, at: Point) -> f32 {
        layout::List::new(self).scroll_at(at)
    }

    /// The furthest the list scrolls.
    pub fn scroll_most(&self) -> f32 {
        layout::List::new(self).most
    }

    /// The scroll nearest to the present one that shows `row` whole, with
    /// its heading when it is the first under one.
    pub fn scroll_to(&self, row: usize) -> f32 {
        layout::List::new(self).scroll_to(row)
    }
}
