//! Window layout: a tree of splits that is turned into rectangles of cells.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    /// Children sit on top of each other (`:split`).
    Stack,
    /// Children sit next to each other (`:vsplit`).
    Side,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Down,
    Up,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    Leaf(usize),
    Split(SplitDir, Vec<Layout>),
}

/// One window on screen. The rectangle includes the window's status row,
/// which is its last row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pane {
    pub win: usize,
    pub rect: Rect,
    pub active: bool,
}

/// A vertical divider between two panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sep {
    pub x: usize,
    pub y: usize,
    pub len: usize,
}

impl Layout {
    pub fn leaves(&self, out: &mut Vec<usize>) {
        match self {
            Layout::Leaf(w) => out.push(*w),
            Layout::Split(_, kids) => kids.iter().for_each(|k| k.leaves(out)),
        }
    }

    /// Divides `r` among the leaves. Side-by-side children are separated by
    /// one column.
    pub fn place(&self, r: Rect, panes: &mut Vec<(usize, Rect)>, seps: &mut Vec<Sep>) {
        match self {
            Layout::Leaf(w) => panes.push((*w, r)),
            Layout::Split(SplitDir::Side, kids) => {
                let n = kids.len().max(1);
                let usable = r.w.saturating_sub(n - 1);
                let (base, extra) = (usable / n, usable % n);
                let mut x = r.x;
                for (i, k) in kids.iter().enumerate() {
                    let w = base + usize::from(i < extra);
                    k.place(Rect { x, y: r.y, w, h: r.h }, panes, seps);
                    x += w;
                    if i + 1 < n {
                        seps.push(Sep { x, y: r.y, len: r.h });
                        x += 1;
                    }
                }
            }
            Layout::Split(SplitDir::Stack, kids) => {
                let n = kids.len().max(1);
                let (base, extra) = (r.h / n, r.h % n);
                let mut y = r.y;
                for (i, k) in kids.iter().enumerate() {
                    let h = base + usize::from(i < extra);
                    k.place(Rect { x: r.x, y, w: r.w, h }, panes, seps);
                    y += h;
                }
            }
        }
    }

    /// Puts `new_win` before `win` (left or above, as Vim does). Joins the
    /// parent when it already splits in the same direction, so repeated
    /// `:vsplit` gives equal columns.
    pub fn split(&mut self, win: usize, dir: SplitDir, new_win: usize) -> bool {
        match self {
            Layout::Leaf(w) if *w == win => {
                *self = Layout::Split(dir, vec![Layout::Leaf(new_win), Layout::Leaf(win)]);
                true
            }
            Layout::Leaf(_) => false,
            Layout::Split(d, kids) => {
                if let Some(i) = kids.iter().position(|k| matches!(k, Layout::Leaf(w) if *w == win)) {
                    if *d == dir {
                        kids.insert(i, Layout::Leaf(new_win));
                    } else {
                        kids[i] = Layout::Split(dir, vec![Layout::Leaf(new_win), Layout::Leaf(win)]);
                    }
                    return true;
                }
                kids.iter_mut().any(|k| k.split(win, dir, new_win))
            }
        }
    }

    /// Removes a leaf. A split left with one child is replaced by it.
    pub fn remove(&mut self, win: usize) -> bool {
        let Layout::Split(_, kids) = self else { return false };
        if let Some(i) = kids.iter().position(|k| matches!(k, Layout::Leaf(w) if *w == win)) {
            kids.remove(i);
        } else if !kids.iter_mut().any(|k| k.remove(win)) {
            return false;
        }
        if kids.len() == 1 {
            let only = kids.remove(0);
            *self = only;
        }
        true
    }

    /// Window numbers above `removed` move down by one.
    pub fn shift_after(&mut self, removed: usize) {
        match self {
            Layout::Leaf(w) => {
                if *w > removed {
                    *w -= 1;
                }
            }
            Layout::Split(_, kids) => kids.iter_mut().for_each(|k| k.shift_after(removed)),
        }
    }
}

/// The pane to move to from `active` in direction `dir`, if there is one.
pub fn neighbor(panes: &[Pane], active: usize, dir: Dir) -> Option<usize> {
    let a = panes.iter().find(|p| p.win == active)?.rect;
    let overlap = |a0: usize, a1: usize, b0: usize, b1: usize| a0 < b1 && b0 < a1;
    let mut best: Option<(usize, usize, usize)> = None; // (distance, offset, win)
    for p in panes.iter().filter(|p| p.win != active) {
        let r = p.rect;
        let (dist, off) = match dir {
            Dir::Left if r.x + r.w <= a.x && overlap(a.y, a.y + a.h, r.y, r.y + r.h) => {
                (a.x - (r.x + r.w), a.y.abs_diff(r.y))
            }
            Dir::Right if r.x >= a.x + a.w && overlap(a.y, a.y + a.h, r.y, r.y + r.h) => {
                (r.x - (a.x + a.w), a.y.abs_diff(r.y))
            }
            Dir::Up if r.y + r.h <= a.y && overlap(a.x, a.x + a.w, r.x, r.x + r.w) => {
                (a.y - (r.y + r.h), a.x.abs_diff(r.x))
            }
            Dir::Down if r.y >= a.y + a.h && overlap(a.x, a.x + a.w, r.x, r.x + r.w) => {
                (r.y - (a.y + a.h), a.x.abs_diff(r.x))
            }
            _ => continue,
        };
        if best.map_or(true, |(d, o, _)| (dist, off) < (d, o)) {
            best = Some((dist, off, p.win));
        }
    }
    best.map(|(_, _, w)| w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(l: &Layout, r: Rect) -> (Vec<(usize, Rect)>, Vec<Sep>) {
        let (mut p, mut s) = (vec![], vec![]);
        l.place(r, &mut p, &mut s);
        (p, s)
    }

    #[test]
    fn side_split_leaves_a_column_for_the_divider() {
        let mut l = Layout::Leaf(0);
        assert!(l.split(0, SplitDir::Side, 1));
        let (p, s) = place(&l, Rect { x: 0, y: 1, w: 81, h: 20 });
        assert_eq!(p[0].1, Rect { x: 0, y: 1, w: 40, h: 20 });
        assert_eq!(p[1].1, Rect { x: 41, y: 1, w: 40, h: 20 });
        assert_eq!(s, vec![Sep { x: 40, y: 1, len: 20 }]);
    }

    #[test]
    fn repeated_side_splits_share_one_row_of_columns() {
        let mut l = Layout::Leaf(0);
        l.split(0, SplitDir::Side, 1);
        l.split(1, SplitDir::Side, 2);
        let (p, _) = place(&l, Rect { x: 0, y: 0, w: 62, h: 10 });
        assert_eq!(p.iter().map(|(_, r)| r.w).collect::<Vec<_>>(), vec![20, 20, 20]);
    }

    #[test]
    fn stack_gives_the_extra_row_to_the_first_pane() {
        let mut l = Layout::Leaf(0);
        l.split(0, SplitDir::Stack, 1);
        let (p, s) = place(&l, Rect { x: 0, y: 0, w: 30, h: 11 });
        assert_eq!((p[0].1.h, p[1].1.h, p[1].1.y), (6, 5, 6));
        assert!(s.is_empty());
    }

    #[test]
    fn removing_a_leaf_collapses_the_split() {
        let mut l = Layout::Leaf(0);
        l.split(0, SplitDir::Side, 1);
        assert!(l.remove(0));
        l.shift_after(0);
        assert_eq!(l, Layout::Leaf(0));
    }

    #[test]
    fn neighbor_follows_the_geometry() {
        let mut l = Layout::Leaf(0);
        l.split(0, SplitDir::Side, 1);
        l.split(1, SplitDir::Stack, 2);
        let (p, _) = place(&l, Rect { x: 0, y: 0, w: 81, h: 20 });
        let panes: Vec<Pane> = p.iter().map(|(w, r)| Pane { win: *w, rect: *r, active: false }).collect();
        // new windows go left and above: the left column is [2 over 1], the right one is 0
        assert_eq!(neighbor(&panes, 2, Dir::Right), Some(0));
        assert_eq!(neighbor(&panes, 1, Dir::Up), Some(2));
        assert_eq!(neighbor(&panes, 0, Dir::Left).is_some(), true);
        assert_eq!(neighbor(&panes, 2, Dir::Left), None);
    }
}
