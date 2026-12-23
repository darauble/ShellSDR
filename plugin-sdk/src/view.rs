//! The view model a service describes and ShellSDR draws (spec 47.8), the
//! commands ShellSDR sends back (47.10) and the effects a command answers
//! with.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The view of a plugin type, as ShellSDR draws it in the Work Area.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    /// The status line under the menu bar.
    #[serde(default)]
    pub status: String,
    /// One line over the view; `alert` also rings the bell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<Banner>,
    #[serde(default)]
    pub tabs: Vec<Tab>,
    /// The tab shown (an id of `tabs`; empty: the first).
    #[serde(default)]
    pub tab: String,
    /// The detail beside or under the list (a `records` tab shows the
    /// record's declared fields when this is None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Detail>,
    /// The function-key bar: (key 1..=10, label, command). Empty: ShellSDR's
    /// own (Help, View, Detail, Search, Follow, Menu).
    #[serde(default)]
    pub fkeys: Vec<(u8, String, String)>,
    /// The F9 menu bar.
    #[serde(default)]
    pub menus: Vec<Menu>,
    /// The view's letter keys: (letter, command), before the global ones.
    #[serde(default)]
    pub letters: Vec<(String, String)>,
    /// Markers per plot id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub markers: std::collections::BTreeMap<String, Vec<Marker>>,
}

/// The banner's text and level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Banner {
    pub text: String,
    #[serde(default)]
    pub level: Level,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Info,
    Alert,
}

/// A tab of the view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: String,
    pub title: String,
    #[serde(flatten)]
    pub kind: TabKind,
}

impl Tab {
    /// ShellSDR's list of the type's records.
    pub fn records(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            kind: TabKind::Records,
        }
    }
}

/// What a tab shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabKind {
    /// ShellSDR's list of the records (`Describe::records`): follow, search,
    /// filters, other days.
    Records,
    /// The plugin's rows, virtualized: the model carries only the rows the
    /// viewport asks for (`first`, `count`), with the total.
    Table {
        /// `field` is the cell's id (the cells come in the columns' order).
        #[serde(default)]
        columns: Vec<crate::Column>,
        #[serde(default)]
        rows: Rows,
    },
    /// Lines of text, scrolled by ShellSDR; the tail followed.
    Text {
        #[serde(default)]
        lines: Vec<String>,
    },
    /// Every VFO's channels, from the procs' status frames
    /// ([`crate::Frame::channels`]).
    Channels,
    /// A picture the service made (`Host::picture_begin`).
    Picture {
        #[serde(default)]
        picture: String,
    },
    /// A plot the description declares (`Describe::plots`).
    Plot {
        #[serde(default)]
        plot: String,
    },
}

/// Rows of a table: `items` from row `first` of `total`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rows {
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub first: usize,
    #[serde(default)]
    pub items: Vec<Row>,
}

/// A row: its stable key (the cursor and the commands name it), its cells.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub key: String,
    pub cells: Vec<String>,
}

impl Row {
    pub fn new(key: impl Into<String>, cells: Vec<String>) -> Self {
        Self {
            key: key.into(),
            cells,
        }
    }
}

/// A marker on a plot (a frequency, a width, a label); `drag`: the user
/// may move it (a click picks it, the next click places it: the command
/// `marker_moved` with `marker` and `x`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub id: String,
    /// On the plot's x axis: Hz from the VFO (`channel`), Hz of audio
    /// (`audio`), or the plugin's own unit (`plugin`).
    pub x: f64,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub drag: bool,
}

/// The detail: a title and (label, value) lines.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Detail {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub lines: Vec<(String, String)>,
}

/// An F9 menu.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Menu {
    pub title: String,
    pub items: Vec<MenuItem>,
}

/// A menu item: its label, a key hint, the command, and an on / off state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MenuItem {
    pub label: String,
    #[serde(default)]
    pub key: String,
    pub cmd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, key: impl Into<String>, cmd: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            key: key.into(),
            cmd: cmd.into(),
            on: None,
        }
    }

    /// With an on / off state shown.
    pub fn toggle(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }
}

/// The part of the view on screen (for virtualized tables, 0.6.3-b).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    #[serde(default)]
    pub tab: String,
    #[serde(default)]
    pub first: usize,
    #[serde(default)]
    pub count: usize,
}

/// A command from ShellSDR: a key, a menu item, Enter on a row, a prompt's
/// answer (47.10).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub cmd: String,
    /// The tab in view.
    #[serde(default)]
    pub tab: String,
    /// The selected row's key (a table).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
    /// The selected record (a records tab), as written to the day file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<Value>,
    /// A prompt's answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// A plot click's or a moved marker's place on the plot's x axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    /// The plot clicked, or the marker moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
}

/// What a command makes ShellSDR do (the answer of `svc_command`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Effect {
    /// A notice in the view's menu bar.
    Notice { text: String },
    /// Tune the active VFO (and set its settings, as a bookmark does).
    Tune {
        hz: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings: Option<Value>,
    },
    /// Ask for a text; the answer comes back as `{cmd, text}`.
    Prompt {
        title: String,
        cmd: String,
        #[serde(default)]
        value: String,
    },
    /// Put text on the clipboard.
    Copy { text: String },
    /// Ask for the view again.
    Redraw,
}
