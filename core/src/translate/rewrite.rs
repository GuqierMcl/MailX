//! Put a translation back into the document.
//!
//! The translation is untrusted. It never creates elements: text becomes text
//! nodes, and the only elements in the result are shallow copies of elements
//! that were in the source segment (once each) or the source nodes themselves.
use std::collections::HashSet;

use ego_tree::{NodeId, Tree};
use html5ever::QualName;
use scraper::{
    Node,
    node::{Element, Text},
};

use crate::settings::TranslationComparisonStyle;

use super::{
    Piece, pieces_text,
    walk::{Planned, SlotKind, qual},
    wire,
};

pub(super) fn rewrite(tree: &mut Tree<Node>, plan: &Planned, translation: &str) {
    let decoded = wire::decode(translation);
    let has_text = decoded
        .iter()
        .any(|piece| matches!(piece, Piece::Text(text) if !text.trim().is_empty()));
    if !has_text {
        return;
    }
    let mut pieces = if fits(plan, &decoded) {
        decoded
    } else if plan.slots.iter().any(|slot| slot.required) {
        // Losing a link or an image is worse than leaving the original.
        return;
    } else {
        vec![Piece::Text(pieces_text(&decoded))]
    };
    restore_edges(&mut pieces, plan.lead, plan.trail);
    splice(tree, plan, &pieces);
}

pub(super) fn rewrite_bilingual(
    tree: &mut Tree<Node>,
    plan: &Planned,
    translation: &str,
    style: TranslationComparisonStyle,
    target_lang: Option<&str>,
) {
    let decoded = wire::decode(translation);
    let translated_plain = pieces_text(&decoded);
    let translated_trimmed = translated_plain.trim();
    if translated_trimmed.is_empty() {
        return;
    }
    if translated_trimmed == plan.segment.plain_text().trim() {
        return;
    }
    let mut pieces = if fits(plan, &decoded) {
        decoded
    } else {
        vec![Piece::Text(translated_plain)]
    };
    restore_edges(&mut pieces, false, false);
    splice_bilingual(tree, plan, &pieces, style, target_lang);
}

/// Every placeholder exists in the source with the same kind and is used at
/// most once, and every required one is present.
fn fits(plan: &Planned, pieces: &[Piece]) -> bool {
    // 0 unused, 1 open, 2 done.
    let mut state = vec![0u8; plan.slots.len()];
    let index = |n: u16, kind: SlotKind| {
        let at = usize::from(n).checked_sub(1)?;
        plan.slots
            .get(at)
            .filter(|slot| slot.kind == kind)
            .map(|_| at)
    };
    for piece in pieces {
        match *piece {
            Piece::Text(_) => {}
            Piece::Open(n) => {
                let Some(at) = index(n, SlotKind::Open) else {
                    return false;
                };
                if state[at] != 0 {
                    return false;
                }
                state[at] = 1;
            }
            Piece::Close(n) => {
                let Some(at) = index(n, SlotKind::Open) else {
                    return false;
                };
                if state[at] != 1 {
                    return false;
                }
                state[at] = 2;
            }
            Piece::Break(n) | Piece::Object(n) => {
                let kind = if matches!(piece, Piece::Break(_)) {
                    SlotKind::Break
                } else {
                    SlotKind::Object
                };
                let Some(at) = index(n, kind) else {
                    return false;
                };
                if state[at] != 0 {
                    return false;
                }
                state[at] = 2;
            }
        }
    }
    plan.slots
        .iter()
        .zip(&state)
        .all(|(slot, state)| !slot.required || *state == 2)
}

/// Trim the translation's outer whitespace, then give back the single space
/// the source had at each end.
fn restore_edges(pieces: &mut Vec<Piece>, lead: bool, trail: bool) {
    if let Some(Piece::Text(text)) = pieces.first_mut() {
        *text = text.trim_start().to_owned();
        if text.is_empty() {
            pieces.remove(0);
        }
    }
    if let Some(Piece::Text(text)) = pieces.last_mut() {
        *text = text.trim_end().to_owned();
        if text.is_empty() {
            pieces.pop();
        }
    }
    if lead {
        match pieces.first_mut() {
            Some(Piece::Text(text)) => text.insert(0, ' '),
            _ => pieces.insert(0, Piece::Text(" ".to_owned())),
        }
    }
    if trail {
        match pieces.last_mut() {
            Some(Piece::Text(text)) => text.push(' '),
            _ => pieces.push(Piece::Text(" ".to_owned())),
        }
    }
}

fn splice(tree: &mut Tree<Node>, plan: &Planned, pieces: &[Piece]) {
    // Marks the spot; the old nodes may include the first one that moves.
    let marker = tree.orphan(Node::Text(Text { text: "".into() })).id();
    tree.get_mut(plan.nodes[0])
        .unwrap()
        .insert_id_before(marker);
    let holder = tree
        .orphan(Node::Element(Element::new(qual("span"), vec![])))
        .id();
    let mut parents = vec![holder];
    let mut moved: HashSet<NodeId> = HashSet::new();
    for piece in pieces {
        let parent = *parents.last().unwrap();
        match piece {
            Piece::Text(text) => {
                let node = tree
                    .orphan(Node::Text(Text {
                        text: text.clone().into(),
                    }))
                    .id();
                tree.get_mut(parent).unwrap().append_id(node);
            }
            Piece::Open(n) => {
                let source = plan.slots[usize::from(*n) - 1].node;
                let copy = tree
                    .get(source)
                    .and_then(|node| node.value().as_element())
                    .cloned()
                    .expect("slot is an element");
                let node = tree.orphan(Node::Element(copy)).id();
                tree.get_mut(parent).unwrap().append_id(node);
                parents.push(node);
            }
            Piece::Close(_) => {
                if parents.len() > 1 {
                    parents.pop();
                }
            }
            Piece::Break(n) | Piece::Object(n) => {
                let source = plan.slots[usize::from(*n) - 1].node;
                moved.insert(source);
                tree.get_mut(parent).unwrap().append_id(source);
            }
        }
    }
    let built: Vec<NodeId> = tree
        .get(holder)
        .unwrap()
        .children()
        .map(|node| node.id())
        .collect();
    for node in built {
        tree.get_mut(marker).unwrap().insert_id_before(node);
    }
    for node in &plan.nodes {
        if !moved.contains(node) {
            tree.get_mut(*node).unwrap().detach();
        }
    }
    tree.get_mut(marker).unwrap().detach();
}

fn clone_object_without_images(tree: &mut Tree<Node>, root: NodeId) -> Option<NodeId> {
    let cloned_root = match tree.get(root)?.value() {
        Node::Element(el) if el.name() == "img" => return None,
        Node::Element(el) => tree.orphan(Node::Element(el.clone())).id(),
        Node::Text(text) => tree.orphan(Node::Text(text.clone())).id(),
        _ => return None,
    };
    let mut stack = vec![(root, cloned_root)];
    while let Some((src, dst)) = stack.pop() {
        let children: Vec<NodeId> = tree
            .get(src)
            .unwrap()
            .children()
            .map(|child| child.id())
            .collect();
        for child_id in children {
            let cloned_child = match tree.get(child_id).unwrap().value() {
                Node::Element(el) if el.name() == "img" => continue,
                Node::Element(el) => tree.orphan(Node::Element(el.clone())).id(),
                Node::Text(text) => tree.orphan(Node::Text(text.clone())).id(),
                _ => continue,
            };
            tree.get_mut(dst).unwrap().append_id(cloned_child);
            stack.push((child_id, cloned_child));
        }
    }
    Some(cloned_root)
}

fn splice_bilingual(
    tree: &mut Tree<Node>,
    plan: &Planned,
    pieces: &[Piece],
    style: TranslationComparisonStyle,
    target_lang: Option<&str>,
) {
    let Some(&anchor) = plan.nodes.last() else {
        return;
    };
    let mut wrapper_el = Element::new(qual("span"), vec![]);
    wrapper_el.attrs.push((
        QualName::new(None, "".into(), "class".into()),
        format!("mailx-tr mailx-tr--{}", style.as_str()).into(),
    ));
    if let Some(lang) = target_lang.filter(|lang| {
        !lang.is_empty()
            && lang.len() <= 32
            && lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        wrapper_el
            .attrs
            .push((QualName::new(None, "".into(), "lang".into()), lang.into()));
    }
    let wrapper = tree.orphan(Node::Element(wrapper_el)).id();
    let mut parents = vec![wrapper];
    let mut has_visible_text = false;
    for piece in pieces {
        let parent = *parents.last().unwrap();
        match piece {
            Piece::Text(text) => {
                if !text.trim().is_empty() {
                    has_visible_text = true;
                }
                let node = tree
                    .orphan(Node::Text(Text {
                        text: text.clone().into(),
                    }))
                    .id();
                tree.get_mut(parent).unwrap().append_id(node);
            }
            Piece::Open(n) => {
                let source = plan.slots[usize::from(*n) - 1].node;
                let copy = tree
                    .get(source)
                    .and_then(|node| node.value().as_element())
                    .cloned()
                    .expect("slot is an element");
                let node = tree.orphan(Node::Element(copy)).id();
                tree.get_mut(parent).unwrap().append_id(node);
                parents.push(node);
            }
            Piece::Close(_) => {
                if parents.len() > 1 {
                    parents.pop();
                }
            }
            Piece::Break(_) => {
                let br = tree
                    .orphan(Node::Element(Element::new(qual("br"), vec![])))
                    .id();
                tree.get_mut(parent).unwrap().append_id(br);
            }
            Piece::Object(n) => {
                let source = plan.slots[usize::from(*n) - 1].node;
                if let Some(cloned) = clone_object_without_images(tree, source) {
                    tree.get_mut(parent).unwrap().append_id(cloned);
                }
            }
        }
    }
    if has_visible_text {
        tree.get_mut(anchor).unwrap().insert_id_after(wrapper);
    }
}
