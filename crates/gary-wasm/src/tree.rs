//! Validated WIT [`ui::Tree`] wrapper and height-tracking tri-color DFS verifier.

use std::ops::Deref;

use crate::error::WasmError;
use crate::slot::gary::plugin::ui;

pub(crate) const MAX_TREE_DEPTH: usize = 64;

/// A [`ui::Tree`] verified to be non-empty, in-bounds, acyclic, and within [`MAX_TREE_DEPTH`].
#[derive(Debug, Clone)]
pub struct ValidatedTree(ui::Tree);

impl ValidatedTree {
    /// Parses and validates a raw WIT [`ui::Tree`].
    pub fn parse(tree: ui::Tree) -> Result<Self, WasmError> {
        validate_tree(&tree)?;
        Ok(Self(tree))
    }
}

impl Deref for ValidatedTree {
    type Target = ui::Tree;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

fn validate_tree(tree: &ui::Tree) -> Result<(), WasmError> {
    if tree.nodes.is_empty() {
        return Err(WasmError::InvalidTree("ui tree has no nodes".to_owned()));
    }
    if (tree.root as usize) >= tree.nodes.len() {
        return Err(WasmError::InvalidTree(format!(
            "root node {} out of bounds (len={})",
            tree.root,
            tree.nodes.len()
        )));
    }
    let mut state = vec![0u8; tree.nodes.len()];
    let _height = validate_node(tree, tree.root, 0, &mut state)?;
    Ok(())
}

fn validate_node(
    tree: &ui::Tree,
    id: ui::NodeId,
    depth: usize,
    state: &mut [u8],
) -> Result<usize, WasmError> {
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
    if mark >= 2 {
        let height = (mark - 2) as usize;
        if depth + height > MAX_TREE_DEPTH {
            return Err(WasmError::InvalidTree(
                "ui tree nesting exceeded depth limit".to_owned(),
            ));
        }
        return Ok(height);
    }
    if mark == 1 {
        return Err(WasmError::InvalidTree(format!(
            "cycle detected at node {id}"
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
    let mut max_child_height = 0usize;
    let mut has_child = false;
    let children: &[ui::NodeId] = match node {
        ui::Node::BarPill(p) => &p.children,
        ui::Node::Popover(p) => &p.children,
        ui::Node::OsdPill(p) => &p.children,
        ui::Node::Row(p) | ui::Node::Col(p) => &p.children,
        ui::Node::PanelHeader(p) => {
            if let Some(trailing) = p.trailing {
                max_child_height =
                    max_child_height.max(validate_node(tree, trailing, depth + 1, state)?);
                has_child = true;
            }
            &[]
        }
        ui::Node::ListRow(p) => {
            if let Some(trailing) = p.trailing {
                max_child_height =
                    max_child_height.max(validate_node(tree, trailing, depth + 1, state)?);
                has_child = true;
            }
            &[]
        }
        ui::Node::SectionLabel(_)
        | ui::Node::Hairline
        | ui::Node::Slider(_)
        | ui::Node::ToggleSwitch(_)
        | ui::Node::IconButton(_)
        | ui::Node::ProgressTrack(_)
        | ui::Node::EmptyState(_)
        | ui::Node::NowPlayingArtwork(_)
        | ui::Node::Segmented(_)
        | ui::Node::Symbol(_)
        | ui::Node::Label(_)
        | ui::Node::Spacer => &[],
    };
    for child in children {
        max_child_height = max_child_height.max(validate_node(tree, *child, depth + 1, state)?);
        has_child = true;
    }
    let height = if has_child { max_child_height + 1 } else { 0 };
    if let Some(slot) = state.get_mut(idx) {
        *slot = 2u8.saturating_add(height as u8);
    }
    Ok(height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_tree_accepts_valid_and_rejects_bad_trees() {
        let valid = ui::Tree {
            nodes: vec![
                ui::Node::Hairline,
                ui::Node::Popover(ui::PopoverProps {
                    width: 240.0,
                    animate: false,
                    children: vec![0],
                }),
            ],
            root: 1,
        };
        assert!(validate_tree(&valid).is_ok());

        let bad_root = ui::Tree {
            nodes: vec![ui::Node::Hairline],
            root: 9,
        };
        assert!(validate_tree(&bad_root).is_err());

        let bad_child = ui::Tree {
            nodes: vec![ui::Node::Row(ui::StackProps {
                gap: 4.0,
                align: None,
                justify: None,
                children: vec![5],
            })],
            root: 0,
        };
        assert!(validate_tree(&bad_child).is_err());

        let cyclic = ui::Tree {
            nodes: vec![ui::Node::Col(ui::StackProps {
                gap: 4.0,
                align: None,
                justify: None,
                children: vec![0],
            })],
            root: 0,
        };
        assert!(validate_tree(&cyclic).is_err());

        let mut deep_nodes = Vec::with_capacity(MAX_TREE_DEPTH + 2);
        deep_nodes.push(ui::Node::Hairline);
        for i in 0..=MAX_TREE_DEPTH {
            deep_nodes.push(ui::Node::Col(ui::StackProps {
                gap: 0.0,
                align: None,
                justify: None,
                children: vec![i as u32],
            }));
        }
        let too_deep = ui::Tree {
            root: (deep_nodes.len() - 1) as u32,
            nodes: deep_nodes,
        };
        assert!(validate_tree(&too_deep).is_err());

        let mut dag_nodes = vec![ui::Node::Hairline];
        for i in 0..10 {
            dag_nodes.push(ui::Node::Col(ui::StackProps {
                gap: 0.0,
                align: None,
                justify: None,
                children: vec![i as u32],
            }));
        }
        let shared = 10u32;
        for i in 0..56 {
            let child = if i == 0 {
                shared
            } else {
                (dag_nodes.len() - 1) as u32
            };
            dag_nodes.push(ui::Node::Col(ui::StackProps {
                gap: 0.0,
                align: None,
                justify: None,
                children: vec![child],
            }));
        }
        let deep_tail = (dag_nodes.len() - 1) as u32;
        dag_nodes.push(ui::Node::Col(ui::StackProps {
            gap: 0.0,
            align: None,
            justify: None,
            children: vec![shared, deep_tail],
        }));
        let dag_too_deep = ui::Tree {
            root: (dag_nodes.len() - 1) as u32,
            nodes: dag_nodes,
        };
        assert!(validate_tree(&dag_too_deep).is_err());
    }
}
