//! Undo tree. Every committed change is a node; undoing and then editing
//! starts a new branch instead of discarding the old one.

#[derive(Clone, Debug)]
pub struct Edit {
    pub at: usize,
    pub removed: String,
    pub inserted: String,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub parent: usize,
    pub children: Vec<usize>,
    pub edits: Vec<Edit>,
    /// Cursor before the change and after it, as char indices.
    pub before: usize,
    pub after: usize,
    pub seq: usize,
}

#[derive(Clone, Debug)]
pub struct UndoTree {
    pub nodes: Vec<Node>,
    pub cur: usize,
    /// Child to follow on redo, per node.
    pub hint: Vec<Option<usize>>,
}

impl UndoTree {
    pub fn new() -> Self {
        Self {
            nodes: vec![Node { parent: 0, children: vec![], edits: vec![], before: 0, after: 0, seq: 0 }],
            cur: 0,
            hint: vec![None],
        }
    }

    pub fn push(&mut self, edits: Vec<Edit>, before: usize, after: usize) -> usize {
        let id = self.nodes.len();
        let seq = id;
        self.nodes.push(Node { parent: self.cur, children: vec![], edits, before, after, seq });
        self.hint.push(None);
        self.nodes[self.cur].children.push(id);
        self.hint[self.cur] = Some(id);
        self.cur = id;
        id
    }

    pub fn redo_target(&self) -> Option<usize> {
        let node = &self.nodes[self.cur];
        self.hint[self.cur].or_else(|| node.children.last().copied())
    }

    fn ancestors(&self, mut id: usize) -> Vec<usize> {
        let mut v = vec![id];
        while id != 0 {
            id = self.nodes[id].parent;
            v.push(id);
        }
        v
    }

    /// Nodes to undo (in order) and then nodes to redo (in order) to get
    /// from the current state to `target`.
    pub fn path_to(&self, target: usize) -> (Vec<usize>, Vec<usize>) {
        let up = self.ancestors(self.cur);
        let down = self.ancestors(target);
        let lca = *up.iter().find(|n| down.contains(n)).unwrap_or(&0);
        let undo: Vec<usize> = up.iter().copied().take_while(|n| *n != lca).collect();
        let mut redo: Vec<usize> = down.iter().copied().take_while(|n| *n != lca).collect();
        redo.reverse();
        (undo, redo)
    }
}

impl Default for UndoTree {
    fn default() -> Self {
        Self::new()
    }
}
