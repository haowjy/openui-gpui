//! Edit mode (spec §7): a patch of changed statements merged into a program by name.

use std::collections::HashSet;

use indexmap::IndexMap;

use crate::js;
use crate::lex::tokenize;
use crate::source::strip_fences;
use crate::syntax::{expression, split};
use crate::value::Node;

struct Stmt {
    id: String,
    node: Node,
    raw: String,
}

fn parse(input: &str) -> Vec<Stmt> {
    split(&tokenize(input))
        .into_iter()
        .map(|s| Stmt {
            node: expression(&s.tokens),
            raw: js::trim_end(&input[s.start..s.end.max(s.start).min(input.len())]).to_string(),
            id: s.id,
        })
        .collect()
}

fn refs(node: &Node, out: &mut HashSet<String>) {
    node.walk(&mut |n| match n {
        Node::Ref(name) | Node::Result { name, .. } => {
            out.insert(name.clone());
        }
        _ => {}
    });
}

/// `patch` merged into `existing`: a name in the patch replaces the original, a new one is
/// appended, `name = null` deletes, and what `root` cannot reach goes (state stays).
pub fn merge(existing: &str, patch: &str) -> String {
    merge_with_root(existing, patch, "root")
}

/// Like [`merge`], but prunes statements unreachable from `root_id` instead of `"root"`.
pub fn merge_with_root(existing: &str, patch: &str, root_id: &str) -> String {
    let old = parse(existing);
    let new = parse(&strip_fences(patch));
    if old.is_empty() {
        return new.into_iter().map(|s| s.raw).collect::<Vec<_>>().join("\n");
    }
    if new.is_empty() {
        return existing.to_string();
    }
    let mut merged: IndexMap<String, (String, Node)> = IndexMap::new();
    for s in old {
        merged.insert(s.id, (s.raw, s.node));
    }
    for s in new {
        if s.node == Node::Null {
            merged.shift_remove(&s.id);
            continue;
        }
        merged.insert(s.id, (s.raw, s.node));
    }
    if merged.contains_key(root_id) {
        let mut reachable: HashSet<String> = HashSet::from([root_id.to_string()]);
        let mut queue = vec![root_id.to_string()];
        while let Some(id) = queue.pop() {
            let Some((_, node)) = merged.get(&id) else { continue };
            let mut found = HashSet::new();
            refs(node, &mut found);
            for r in found {
                if merged.contains_key(&r) && reachable.insert(r.clone()) {
                    queue.push(r);
                }
            }
        }
        merged.retain(|id, _| reachable.contains(id) || id.starts_with('$'));
    }
    merged.into_values().map(|(raw, _)| raw).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn merging_under_a_custom_root_prunes_what_it_no_longer_reaches() {
        let existing = "main = Stack([a, b])\na = Text(\"A\")\nb = Text(\"B\")\n$keep = 1";
        let merged = super::merge_with_root(existing, "main = Stack([a])", "main");
        assert!(merged.contains("main = Stack([a])"));
        assert!(merged.contains("a = Text(\"A\")"));
        assert!(!merged.contains("b = Text(\"B\")"), "b should be pruned: {merged}");
        assert!(merged.contains("$keep = 1"), "state stays");
    }
}
