//! Validated WIT [`ui::Tree`] wrapper with strict-tree verification and float sanitization.

use std::ops::Deref;
use std::sync::Arc;

use gary_types::{InvariantViolation, ensure};

use crate::error::WasmError;
use crate::slot::gary::plugin::ui;

pub(crate) const MAX_TREE_NODES: usize = 1024;
pub(crate) const MAX_TREE_DEPTH: usize = 64;
pub(crate) const MAX_SEGMENTED_OPTIONS: usize = 32;

const MIN_ICON_SIZE: f32 = 4.0;
const MAX_ICON_SIZE: f32 = 128.0;
const DEFAULT_SYMBOL_SIZE: f32 = 14.0;
const MIN_ICON_BUTTON_SIZE: f32 = 8.0;
const MAX_ICON_BUTTON_SIZE: f32 = 128.0;
const DEFAULT_ICON_BUTTON_SIZE: f32 = 24.0;
const DEFAULT_ICON_BUTTON_ICON_SIZE: f32 = 13.0;
const MIN_ARTWORK_SIZE: f32 = 8.0;
const MAX_ARTWORK_SIZE: f32 = 256.0;
const DEFAULT_ARTWORK_SIZE: f32 = 48.0;
const MAX_ARTWORK_RADIUS: f32 = 128.0;
const MIN_SURFACE_WIDTH: f32 = 64.0;
const MAX_SURFACE_WIDTH: f32 = 1200.0;
const DEFAULT_POPOVER_WIDTH: f32 = 280.0;
const DEFAULT_OSD_WIDTH: f32 = 240.0;
const MIN_PROGRESS_WIDTH: f32 = 8.0;
const MAX_PROGRESS_WIDTH: f32 = 1200.0;
const MAX_GAP_OR_PADDING: f32 = 64.0;
const DEFAULT_BAR_PILL_PX: f32 = 7.0;
const DEFAULT_BAR_PILL_GAP: f32 = 6.0;
const MIN_LABEL_SIZE: f32 = 6.0;
const MAX_LABEL_SIZE: f32 = 72.0;
const DEFAULT_LABEL_SIZE: f32 = 12.0;
const MAX_LABEL_WIDTH: f32 = 1200.0;
const MIN_LABEL_MAX_WIDTH: f32 = 1.0;
const MIN_COL_MAX_HEIGHT: f32 = 16.0;
const MAX_COL_MAX_HEIGHT: f32 = 1200.0;

/// A [`ui::Tree`] verified to be a non-empty strict tree within node, depth, option, and float
/// bounds. Clones in O(1) via [`Arc`].
#[derive(Debug, Clone)]
pub struct ValidatedTree(Arc<ui::Tree>);

impl ValidatedTree {
    /// Parses, validates, and sanitizes a raw WIT [`ui::Tree`].
    pub fn parse(mut tree: ui::Tree) -> Result<Self, WasmError> {
        validate_structure(&tree)?;
        for node in &mut tree.nodes {
            sanitize_node_floats(node);
        }
        Ok(Self(Arc::new(tree)))
    }

    /// Verifies structural and float invariants of this validated tree.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        validate_structure(&self.0)
            .map_err(|err| InvariantViolation::new("ValidatedTree", err.to_string()))?;
        for (idx, node) in self.0.nodes.iter().enumerate() {
            check_node_floats(idx, node)?;
        }
        Ok(())
    }
}

impl Deref for ValidatedTree {
    type Target = ui::Tree;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

fn clamp_finite(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() {
        let clamped = value.clamp(min, max);
        if clamped == 0.0 { 0.0 } else { clamped }
    } else {
        default
    }
}

fn clamp_opt_finite_or_drop(value: Option<f32>, min: f32, max: f32) -> Option<f32> {
    value.filter(|v| v.is_finite()).map(|v| {
        let clamped = v.clamp(min, max);
        if clamped == 0.0 { 0.0 } else { clamped }
    })
}

fn is_valid_float(value: f32, min: f32, max: f32) -> bool {
    value.is_finite() && (min..=max).contains(&value) && !(value == 0.0 && value.is_sign_negative())
}

fn sanitize_node_floats(node: &mut ui::Node) {
    match node {
        ui::Node::BarPill(p) => {
            p.px =
                p.px.map(|v| clamp_finite(v, 0.0, MAX_GAP_OR_PADDING, DEFAULT_BAR_PILL_PX));
            p.gap = p
                .gap
                .map(|v| clamp_finite(v, 0.0, MAX_GAP_OR_PADDING, DEFAULT_BAR_PILL_GAP));
        }
        ui::Node::Popover(p) => {
            p.width = clamp_finite(
                p.width,
                MIN_SURFACE_WIDTH,
                MAX_SURFACE_WIDTH,
                DEFAULT_POPOVER_WIDTH,
            );
        }
        ui::Node::OsdPill(p) => {
            p.width = clamp_finite(
                p.width,
                MIN_SURFACE_WIDTH,
                MAX_SURFACE_WIDTH,
                DEFAULT_OSD_WIDTH,
            );
        }
        ui::Node::Slider(p) => {
            p.value = crate::clamp_unit(p.value);
        }
        ui::Node::IconButton(p) => {
            p.size = p.size.map(|v| {
                clamp_finite(
                    v,
                    MIN_ICON_BUTTON_SIZE,
                    MAX_ICON_BUTTON_SIZE,
                    DEFAULT_ICON_BUTTON_SIZE,
                )
            });
            p.icon_size = p.icon_size.map(|v| {
                clamp_finite(
                    v,
                    MIN_ICON_SIZE,
                    MAX_ICON_SIZE,
                    DEFAULT_ICON_BUTTON_ICON_SIZE,
                )
            });
        }
        ui::Node::ProgressTrack(p) => {
            p.value = crate::clamp_unit(p.value);
            p.width = clamp_opt_finite_or_drop(p.width, MIN_PROGRESS_WIDTH, MAX_PROGRESS_WIDTH);
        }
        ui::Node::NowPlayingArtwork(p) => {
            p.size = clamp_finite(
                p.size,
                MIN_ARTWORK_SIZE,
                MAX_ARTWORK_SIZE,
                DEFAULT_ARTWORK_SIZE,
            );
            p.radius = p
                .radius
                .map(|v| clamp_finite(v, 0.0, MAX_ARTWORK_RADIUS, 0.0));
        }
        ui::Node::Symbol(p) => {
            p.size = p
                .size
                .map(|v| clamp_finite(v, MIN_ICON_SIZE, MAX_ICON_SIZE, DEFAULT_SYMBOL_SIZE));
        }
        ui::Node::Label(p) => {
            p.size = p
                .size
                .map(|v| clamp_finite(v, MIN_LABEL_SIZE, MAX_LABEL_SIZE, DEFAULT_LABEL_SIZE));
            p.width = clamp_opt_finite_or_drop(p.width, 0.0, MAX_LABEL_WIDTH);
            p.max_width =
                clamp_opt_finite_or_drop(p.max_width, MIN_LABEL_MAX_WIDTH, MAX_LABEL_WIDTH);
        }
        ui::Node::Row(p) => {
            p.gap = clamp_finite(p.gap, 0.0, MAX_GAP_OR_PADDING, 0.0);
        }
        ui::Node::Col(p) => {
            p.gap = clamp_finite(p.gap, 0.0, MAX_GAP_OR_PADDING, 0.0);
            p.max_height =
                clamp_opt_finite_or_drop(p.max_height, MIN_COL_MAX_HEIGHT, MAX_COL_MAX_HEIGHT);
        }
        ui::Node::PanelHeader(_)
        | ui::Node::SectionLabel(_)
        | ui::Node::Hairline
        | ui::Node::ListRow(_)
        | ui::Node::ToggleSwitch(_)
        | ui::Node::EmptyState(_)
        | ui::Node::Segmented(_)
        | ui::Node::Spacer => {}
    }
}

fn check_node_floats(idx: usize, node: &ui::Node) -> Result<(), InvariantViolation> {
    let ok = match node {
        ui::Node::BarPill(p) => {
            p.px.is_none_or(|v| is_valid_float(v, 0.0, MAX_GAP_OR_PADDING))
                && p.gap
                    .is_none_or(|v| is_valid_float(v, 0.0, MAX_GAP_OR_PADDING))
        }
        ui::Node::Popover(p) => is_valid_float(p.width, MIN_SURFACE_WIDTH, MAX_SURFACE_WIDTH),
        ui::Node::OsdPill(p) => is_valid_float(p.width, MIN_SURFACE_WIDTH, MAX_SURFACE_WIDTH),
        ui::Node::Slider(p) => is_valid_float(p.value, 0.0, 1.0),
        ui::Node::IconButton(p) => {
            p.size
                .is_none_or(|v| is_valid_float(v, MIN_ICON_BUTTON_SIZE, MAX_ICON_BUTTON_SIZE))
                && p.icon_size
                    .is_none_or(|v| is_valid_float(v, MIN_ICON_SIZE, MAX_ICON_SIZE))
        }
        ui::Node::ProgressTrack(p) => {
            is_valid_float(p.value, 0.0, 1.0)
                && p.width
                    .is_none_or(|v| is_valid_float(v, MIN_PROGRESS_WIDTH, MAX_PROGRESS_WIDTH))
        }
        ui::Node::NowPlayingArtwork(p) => {
            is_valid_float(p.size, MIN_ARTWORK_SIZE, MAX_ARTWORK_SIZE)
                && p.radius
                    .is_none_or(|v| is_valid_float(v, 0.0, MAX_ARTWORK_RADIUS))
        }
        ui::Node::Symbol(p) => p
            .size
            .is_none_or(|v| is_valid_float(v, MIN_ICON_SIZE, MAX_ICON_SIZE)),
        ui::Node::Label(p) => {
            p.size
                .is_none_or(|v| is_valid_float(v, MIN_LABEL_SIZE, MAX_LABEL_SIZE))
                && p.width
                    .is_none_or(|v| is_valid_float(v, 0.0, MAX_LABEL_WIDTH))
                && p.max_width
                    .is_none_or(|v| is_valid_float(v, MIN_LABEL_MAX_WIDTH, MAX_LABEL_WIDTH))
        }
        ui::Node::Row(p) => is_valid_float(p.gap, 0.0, MAX_GAP_OR_PADDING),
        ui::Node::Col(p) => {
            is_valid_float(p.gap, 0.0, MAX_GAP_OR_PADDING)
                && p.max_height
                    .is_none_or(|v| is_valid_float(v, MIN_COL_MAX_HEIGHT, MAX_COL_MAX_HEIGHT))
        }
        ui::Node::PanelHeader(_)
        | ui::Node::SectionLabel(_)
        | ui::Node::Hairline
        | ui::Node::ListRow(_)
        | ui::Node::ToggleSwitch(_)
        | ui::Node::EmptyState(_)
        | ui::Node::Segmented(_)
        | ui::Node::Spacer => true,
    };
    ensure(ok, "ValidatedTree", || {
        format!("node {idx} contains out-of-bounds or non-finite float")
    })
}

fn validate_structure(tree: &ui::Tree) -> Result<(), WasmError> {
    if tree.nodes.is_empty() {
        return Err(WasmError::InvalidTree("ui tree has no nodes".to_owned()));
    }
    if tree.nodes.len() > MAX_TREE_NODES {
        return Err(WasmError::InvalidTree(format!(
            "ui tree node count {} exceeds limit {}",
            tree.nodes.len(),
            MAX_TREE_NODES
        )));
    }
    if (tree.root as usize) >= tree.nodes.len() {
        return Err(WasmError::InvalidTree(format!(
            "root node {} out of bounds (len={})",
            tree.root,
            tree.nodes.len()
        )));
    }
    let mut state = vec![0u8; tree.nodes.len()];
    validate_node(tree, tree.root, 0, &mut state)
}

fn validate_node(
    tree: &ui::Tree,
    id: ui::NodeId,
    depth: usize,
    state: &mut [u8],
) -> Result<(), WasmError> {
    if depth > MAX_TREE_DEPTH {
        return Err(WasmError::InvalidTree(
            "ui tree nesting exceeded depth limit".to_owned(),
        ));
    }
    let idx = id as usize;
    let Some(mark) = state.get(idx).copied() else {
        return Err(WasmError::InvalidTree(format!(
            "child node {id} out of bounds (len={})",
            tree.nodes.len()
        )));
    };
    if mark == 1 {
        return Err(WasmError::InvalidTree(format!(
            "cycle detected at node {id}"
        )));
    }
    if mark >= 2 {
        return Err(WasmError::InvalidTree(format!(
            "shared node {id} violates strict tree invariant"
        )));
    }
    let Some(node) = tree.nodes.get(idx) else {
        return Err(WasmError::InvalidTree(format!(
            "child node {id} out of bounds (len={})",
            tree.nodes.len()
        )));
    };
    if let Some(slot) = state.get_mut(idx) {
        *slot = 1;
    }

    match node {
        ui::Node::BarPill(p) => {
            for &child in &p.children {
                validate_node(tree, child, depth + 1, state)?;
            }
        }
        ui::Node::Popover(p) => {
            for &child in &p.children {
                validate_node(tree, child, depth + 1, state)?;
            }
        }
        ui::Node::OsdPill(p) => {
            for &child in &p.children {
                validate_node(tree, child, depth + 1, state)?;
            }
        }
        ui::Node::Row(p) => {
            for &child in &p.children {
                validate_node(tree, child, depth + 1, state)?;
            }
        }
        ui::Node::Col(p) => {
            for &child in &p.children {
                validate_node(tree, child, depth + 1, state)?;
            }
        }
        ui::Node::PanelHeader(p) => {
            if let Some(ui::PanelTrailing::Node(trailing)) = p.trailing {
                validate_node(tree, trailing, depth + 1, state)?;
            }
        }
        ui::Node::ListRow(p) => {
            if let Some(trailing) = p.trailing {
                validate_node(tree, trailing, depth + 1, state)?;
            }
        }
        ui::Node::Segmented(p) => {
            if p.options.len() > MAX_SEGMENTED_OPTIONS {
                return Err(WasmError::InvalidTree(format!(
                    "segmented control option count {} exceeds limit {}",
                    p.options.len(),
                    MAX_SEGMENTED_OPTIONS
                )));
            }
        }
        ui::Node::SectionLabel(_)
        | ui::Node::Hairline
        | ui::Node::Slider(_)
        | ui::Node::ToggleSwitch(_)
        | ui::Node::IconButton(_)
        | ui::Node::ProgressTrack(_)
        | ui::Node::EmptyState(_)
        | ui::Node::NowPlayingArtwork(_)
        | ui::Node::Symbol(_)
        | ui::Node::Label(_)
        | ui::Node::Spacer => {}
    }

    if let Some(slot) = state.get_mut(idx) {
        *slot = 2;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use tear_pbt::prelude::*;

    use super::*;

    fn col_node(children: Vec<ui::NodeId>) -> ui::Node {
        ui::Node::Col(ui::ColProps {
            gap: 0.0,
            align: None,
            justify: None,
            max_height: None,
            children,
        })
    }

    fn reference_strict_tree_valid(tree: &ui::Tree) -> bool {
        if tree.nodes.is_empty() || tree.nodes.len() > MAX_TREE_NODES {
            return false;
        }
        if (tree.root as usize) >= tree.nodes.len() {
            return false;
        }
        let mut seen = BTreeSet::new();
        let mut stack = vec![(tree.root, 0usize)];
        while let Some((id, depth)) = stack.pop() {
            if depth > MAX_TREE_DEPTH || (id as usize) >= tree.nodes.len() || !seen.insert(id) {
                return false;
            }
            match &tree.nodes[id as usize] {
                ui::Node::BarPill(p) => {
                    for &c in &p.children {
                        stack.push((c, depth + 1));
                    }
                }
                ui::Node::Popover(p) => {
                    for &c in &p.children {
                        stack.push((c, depth + 1));
                    }
                }
                ui::Node::OsdPill(p) => {
                    for &c in &p.children {
                        stack.push((c, depth + 1));
                    }
                }
                ui::Node::Row(p) => {
                    for &c in &p.children {
                        stack.push((c, depth + 1));
                    }
                }
                ui::Node::Col(p) => {
                    for &c in &p.children {
                        stack.push((c, depth + 1));
                    }
                }
                ui::Node::PanelHeader(p) => {
                    if let Some(ui::PanelTrailing::Node(c)) = p.trailing {
                        stack.push((c, depth + 1));
                    }
                }
                ui::Node::ListRow(p) => {
                    if let Some(c) = p.trailing {
                        stack.push((c, depth + 1));
                    }
                }
                ui::Node::Segmented(p) if p.options.len() > MAX_SEGMENTED_OPTIONS => {
                    return false;
                }
                _ => {}
            }
        }
        true
    }

    #[test]
    fn validate_tree_enforces_strict_tree_depth_node_and_segmented_caps() {
        let valid = ui::Tree {
            nodes: vec![
                ui::Node::Hairline,
                ui::Node::Popover(ui::PopoverProps {
                    width: 240.0,
                    children: vec![0],
                }),
            ],
            root: 1,
        };
        let parsed = ValidatedTree::parse(valid).expect("valid tree");
        parsed.check_invariants().expect("invariants");

        assert!(
            ValidatedTree::parse(ui::Tree {
                nodes: Vec::new(),
                root: 0,
            })
            .is_err()
        );

        assert!(
            ValidatedTree::parse(ui::Tree {
                nodes: vec![ui::Node::Hairline],
                root: 9,
            })
            .is_err()
        );

        assert!(
            ValidatedTree::parse(ui::Tree {
                nodes: vec![ui::Node::Row(ui::StackProps {
                    gap: 4.0,
                    align: None,
                    justify: None,
                    children: vec![5],
                })],
                root: 0,
            })
            .is_err()
        );

        assert!(
            ValidatedTree::parse(ui::Tree {
                nodes: vec![col_node(vec![0])],
                root: 0,
            })
            .is_err()
        );

        // Shared DAG diamond must be rejected to prevent billion-laughs expansion.
        let diamond = ui::Tree {
            nodes: vec![
                ui::Node::Hairline,
                col_node(vec![0]),
                col_node(vec![0]),
                col_node(vec![1, 2]),
            ],
            root: 3,
        };
        assert!(ValidatedTree::parse(diamond).is_err());

        // Exact MAX_TREE_DEPTH = 64 succeeds; 65 fails.
        let mut depth_64_nodes = Vec::with_capacity(MAX_TREE_DEPTH + 1);
        depth_64_nodes.push(ui::Node::Hairline);
        for i in 0..MAX_TREE_DEPTH {
            depth_64_nodes.push(col_node(vec![i as u32]));
        }
        let depth_64 = ui::Tree {
            root: (depth_64_nodes.len() - 1) as u32,
            nodes: depth_64_nodes.clone(),
        };
        assert!(ValidatedTree::parse(depth_64).is_ok());

        depth_64_nodes.push(col_node(vec![MAX_TREE_DEPTH as u32]));
        let depth_65 = ui::Tree {
            root: (depth_64_nodes.len() - 1) as u32,
            nodes: depth_64_nodes,
        };
        assert!(ValidatedTree::parse(depth_65).is_err());

        // MAX_TREE_NODES + 1 fails.
        let too_many = ui::Tree {
            nodes: vec![ui::Node::Hairline; MAX_TREE_NODES + 1],
            root: 0,
        };
        assert!(ValidatedTree::parse(too_many).is_err());

        // MAX_SEGMENTED_OPTIONS succeeds; +1 fails.
        let seg_ok = ui::Tree {
            nodes: vec![ui::Node::Segmented(ui::SegmentedProps {
                options: vec!["x".to_owned(); MAX_SEGMENTED_OPTIONS],
                selected: 0,
                disabled: false,
                on_select: None,
            })],
            root: 0,
        };
        assert!(ValidatedTree::parse(seg_ok).is_ok());

        let seg_too_many = ui::Tree {
            nodes: vec![ui::Node::Segmented(ui::SegmentedProps {
                options: vec!["x".to_owned(); MAX_SEGMENTED_OPTIONS + 1],
                selected: 0,
                disabled: false,
                on_select: None,
            })],
            root: 0,
        };
        assert!(ValidatedTree::parse(seg_too_many).is_err());
    }

    #[tear_pbt::test]
    fn validated_tree_parse_matches_strict_tree_oracle_on_random_graphs() {
        let g = gens::tuple((
            gens::usize_range(0..=10),
            gens::vec(gens::vec(gens::u32_range(0..=12), 0..=3), 0..=10),
            gens::u32_range(0..=12),
        ));
        property(g, |_cx, (count, child_lists, root)| {
            let mut nodes = Vec::with_capacity(count);
            for i in 0..count {
                let children = child_lists.get(i).cloned().unwrap_or_default();
                if children.is_empty() {
                    nodes.push(ui::Node::Hairline);
                } else {
                    nodes.push(col_node(children));
                }
            }
            let tree = ui::Tree { nodes, root };
            let expected = reference_strict_tree_valid(&tree);
            let actual = ValidatedTree::parse(tree);
            prop_assert_eq!(actual.is_ok(), expected);
            if let Ok(validated) = actual {
                prop_assert!(validated.check_invariants().is_ok());
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn validated_tree_sanitizes_all_hostile_guest_floats() {
        let hostile = gens::constant_from([
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -1e9,
            -1.0,
            -0.0,
            0.0,
            0.5,
            1.0,
            14.0,
            304.0,
            1e9,
        ]);
        let g = gens::tuple((hostile.clone(), hostile.clone(), hostile));
        property(g, |_cx, (a, b, c)| {
            let nodes = vec![
                ui::Node::Symbol(ui::SymbolProps {
                    icon: ui::Icon::Wifi,
                    size: Some(a),
                    tone: None,
                }),
                ui::Node::IconButton(ui::IconButtonProps {
                    icon: ui::Icon::Play,
                    label: "Play".to_owned(),
                    active: false,
                    tone: None,
                    size: Some(a),
                    icon_size: Some(b),
                    round: false,
                    on_press: None,
                }),
                ui::Node::NowPlayingArtwork(ui::ArtworkProps {
                    size: a,
                    radius: Some(b),
                }),
                ui::Node::ProgressTrack(ui::ProgressTrackProps {
                    value: a,
                    width: Some(b),
                    muted: false,
                    tone: None,
                }),
                ui::Node::Slider(ui::SliderProps {
                    value: a,
                    label: "Vol".to_owned(),
                    disabled: false,
                    tone: None,
                    on_change: None,
                }),
                ui::Node::BarPill(ui::BarPillProps {
                    label: "Pill".to_owned(),
                    active: false,
                    gap: Some(a),
                    px: Some(b),
                    on_press: None,
                    on_middle_press: None,
                    on_scroll: None,
                    children: Vec::new(),
                }),
                ui::Node::Label(ui::LabelProps {
                    text: "Hi".to_owned(),
                    size: Some(a),
                    weight: None,
                    tone: None,
                    tabular: false,
                    align: None,
                    width: Some(b),
                    max_width: Some(c),
                    truncate: false,
                }),
                ui::Node::Row(ui::StackProps {
                    gap: a,
                    align: None,
                    justify: None,
                    children: vec![0, 1, 2, 3, 4, 5, 6],
                }),
                ui::Node::Col(ui::ColProps {
                    gap: a,
                    align: None,
                    justify: None,
                    max_height: Some(b),
                    children: vec![7],
                }),
                ui::Node::OsdPill(ui::OsdPillProps {
                    width: a,
                    children: vec![8],
                }),
                ui::Node::Popover(ui::PopoverProps {
                    width: c,
                    children: vec![9],
                }),
            ];
            let tree = ui::Tree { nodes, root: 10 };
            let parsed =
                ValidatedTree::parse(tree).expect("strict tree with hostile floats parses");
            prop_assert!(parsed.check_invariants().is_ok());
        })
        .check();
    }
}
