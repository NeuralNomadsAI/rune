//! Localizable accessibility roles, names, descriptions, and live announcements for
//! [`NodeGraph`](super::NodeGraph).

use std::rc::Rc;

use super::navigation::ArrowKeys;
use super::types::{ConnectionError, PortDirection};
use crate::zoom_pan::WheelMode;

/// Callback overriding default English accessibility copy and live announcements in
/// [`NodeGraph`](super::NodeGraph). Returning `None` falls back to the built-in English text.
pub type NodeGraphLabelsFn = Rc<dyn Fn(NodeGraphLabel<'_>) -> Option<String>>;

/// Accessibility strings and live announcements emitted by [`NodeGraph`](super::NodeGraph).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeGraphLabel<'a> {
    /// Canvas container `role_description` (default `"node graph"`).
    CanvasRoleDescription,
    /// Fallback accessible name when `.label(...)` is unset (default `"Node graph"`).
    CanvasDefaultName,
    /// Canvas accessible description summarizing counts and active interactions.
    CanvasDescription {
        nodes: usize,
        edges: usize,
        wheel_mode: WheelMode,
        read_only: bool,
        box_zoom: bool,
    },
    /// Node or group `role_description` (default `"node group"` / `"graph node"`).
    NodeRoleDescription { is_group: bool },
    /// Node accessible description matching active edit/navigation/port capabilities.
    NodeDescription {
        ports: usize,
        show_ports: bool,
        selected: bool,
        arrow_keys: ArrowKeys,
        read_only: bool,
        draggable: bool,
    },
    /// Interactive port `role_description` (default `"connection port"`).
    PortRoleDescription,
    /// Interactive port accessible name (default `"{label} input port"` / `"{label} output port"`).
    PortName { label: &'a str, direction: PortDirection },
    /// Interactive port accessible description.
    PortDescription {
        node_title: &'a str,
        data_type: Option<&'a str>,
        keyboard_target: bool,
    },
    /// Edge button `role_description` (default `"connection"`).
    EdgeRoleDescription,
    /// Interactive edge label button `role_description` (default `"edge label"`).
    EdgeLabelRoleDescription,
    /// Fallback edge accessible name when the edge has no non-blank label.
    EdgeDefaultName { from: &'a str, to: &'a str },
    /// Focusable edge accessible description.
    EdgeDescription { read_only: bool },
    /// Live announcement after keyboard focus moves to a node.
    AnnounceNode { title: &'a str },
    /// Live announcement after selecting an edge.
    AnnounceSelectedEdge { name: &'a str },
    /// Live announcement after `SelectAll`.
    AnnounceSelectedCount { count: usize },
    /// Live announcement after `Escape` clears selection.
    AnnounceClearedSelection,
    /// Live announcement after `Escape` cancels an active interaction.
    AnnounceCancelledInteraction,
    /// Live announcement after deleting the selection.
    AnnounceDeletedSelection,
    /// Live announcement after completing a connection between ports.
    AnnounceConnectedPorts,
    /// Live announcement after starting keyboard port connection.
    AnnounceStartedConnection { port_label: &'a str },
    /// Live announcement after cancelling keyboard port connection.
    AnnounceCancelledConnection,
    /// Live announcement after an application validator rejects a connection.
    AnnounceConnectionRejected,
    /// Live announcement after built-in validation rejects a connection.
    AnnounceCannotConnect { error: &'a ConnectionError },
}

/// Resolves `label` using `override_fn` when supplied, falling back to the built-in English copy.
pub(super) fn resolve_label(
    override_fn: Option<&NodeGraphLabelsFn>,
    label: NodeGraphLabel<'_>,
) -> String {
    if let Some(f) = override_fn
        && let Some(custom) = f(label)
    {
        return custom;
    }
    default_label(label)
}

fn default_label(label: NodeGraphLabel<'_>) -> String {
    match label {
        NodeGraphLabel::CanvasRoleDescription => "node graph".into(),
        NodeGraphLabel::CanvasDefaultName => "Node graph".into(),
        NodeGraphLabel::CanvasDescription { nodes, edges, wheel_mode, read_only, box_zoom } => {
            let drag_hint = if box_zoom {
                "Shift+drag to zoom to area"
            } else {
                "Shift+drag to box select"
            };
            let wheel_hint = match wheel_mode {
                WheelMode::Pan => "Ctrl/Cmd+scroll to zoom",
                WheelMode::Zoom => "Scroll to zoom, Shift/Ctrl/Cmd+scroll to pan",
            };
            if read_only {
                format!("{nodes} nodes, {edges} edges. Drag to pan, {drag_hint}, {wheel_hint}.")
            } else {
                format!(
                    "{nodes} nodes, {edges} edges. Drag to pan, {drag_hint}, {wheel_hint}, Delete to remove selection."
                )
            }
        }
        NodeGraphLabel::NodeRoleDescription { is_group } => {
            if is_group { "node group".into() } else { "graph node".into() }
        }
        NodeGraphLabel::NodeDescription {
            ports,
            show_ports,
            selected,
            arrow_keys,
            read_only,
            draggable,
        } => {
            let can_move = !read_only && draggable;
            let nav_hint = match (arrow_keys, can_move) {
                (ArrowKeys::Nudge, true) => "Use arrow keys to move, brackets to switch nodes.",
                (ArrowKeys::Focus, true) => {
                    "Use arrow keys or brackets to switch nodes, Alt+arrow keys to move."
                }
                (ArrowKeys::Nudge, false) => "Use brackets to switch nodes.",
                (ArrowKeys::Focus, false) => "Use arrow keys or brackets to switch nodes.",
            };
            if show_ports {
                format!("{ports} ports{}. {nav_hint}", if selected { ", selected" } else { "" })
            } else if selected {
                format!("Selected. {nav_hint}")
            } else {
                nav_hint.into()
            }
        }
        NodeGraphLabel::PortRoleDescription => "connection port".into(),
        NodeGraphLabel::PortName { label, direction } => {
            let dir_name = match direction {
                PortDirection::Input => "input",
                PortDirection::Output => "output",
            };
            [label, " ", dir_name, " port"].concat()
        }
        NodeGraphLabel::PortDescription { node_title, data_type, keyboard_target } => {
            let hint = if keyboard_target {
                ". Press Enter or Space to complete connection."
            } else {
                ". Drag or press Enter to connect."
            };
            let type_len = data_type.map_or(0, |t| 7 + t.len());
            let mut out = String::with_capacity(8 + node_title.len() + type_len + hint.len());
            out.push_str("On node ");
            out.push_str(node_title);
            if let Some(t) = data_type {
                out.push_str(", type ");
                out.push_str(t);
            }
            out.push_str(hint);
            out
        }
        NodeGraphLabel::EdgeRoleDescription => "connection".into(),
        NodeGraphLabel::EdgeLabelRoleDescription => "edge label".into(),
        NodeGraphLabel::EdgeDefaultName { from, to } => format!("From {from} to {to}"),
        NodeGraphLabel::EdgeDescription { read_only } => {
            if read_only {
                "Press Enter or Space to select.".into()
            } else {
                "Press Enter or Space to select, Delete to remove.".into()
            }
        }
        NodeGraphLabel::AnnounceNode { title } => format!("Node {title}"),
        NodeGraphLabel::AnnounceSelectedEdge { name } => format!("Selected {name}"),
        NodeGraphLabel::AnnounceSelectedCount { count } => format!("Selected {count} items"),
        NodeGraphLabel::AnnounceClearedSelection => "Cleared selection".into(),
        NodeGraphLabel::AnnounceCancelledInteraction => "Cancelled graph interaction".into(),
        NodeGraphLabel::AnnounceDeletedSelection => "Deleted selection".into(),
        NodeGraphLabel::AnnounceConnectedPorts => "Connected ports".into(),
        NodeGraphLabel::AnnounceStartedConnection { port_label } => format!(
            "Started connection from {port_label}. Focus a target port and press Enter, or Escape to cancel."
        ),
        NodeGraphLabel::AnnounceCancelledConnection => "Cancelled connection".into(),
        NodeGraphLabel::AnnounceConnectionRejected => "Connection rejected".into(),
        NodeGraphLabel::AnnounceCannotConnect { error } => format!("Cannot connect: {error}"),
    }
}
