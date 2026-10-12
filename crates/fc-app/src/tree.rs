//! 右ペインのフォルダツリーの状態（R-001）。GPUI に依存しない部分だけを置き、単体テストする。
//!
//! 展開したフォルダの中身は、親の行のすぐ後ろに1段深い行として差し込む。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use fc_core::listing::Entry;

/// ツリーの1行。
#[derive(Debug, Clone)]
pub struct Row {
    pub entry: Rc<Entry>,
    pub depth: usize,
    pub expanded: bool,
}

/// 行・選択・カーソル。
#[derive(Debug, Default)]
pub struct Tree {
    pub rows: Vec<Row>,
    pub selected: HashSet<PathBuf>,
    /// キー操作の基準になる行。
    pub cursor: Option<usize>,
    /// Shift による範囲選択の起点。
    anchor: Option<usize>,
}

impl Tree {
    /// 最上位の行を差し替える。選択は消す。
    pub fn set_root(&mut self, entries: Vec<Entry>) {
        self.rows = entries
            .into_iter()
            .map(|e| Row {
                entry: Rc::new(e),
                depth: 0,
                expanded: false,
            })
            .collect();
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
    }

    /// 読み直した内容で行を作り直す。`children` は展開していたフォルダとその中身（親が先）。
    /// 選択とカーソルは、まだ存在する項目だけ引き継ぐ。
    pub fn restore(
        &mut self,
        root: Vec<Entry>,
        children: Vec<(PathBuf, Vec<Entry>)>,
        selected: HashSet<PathBuf>,
        cursor: Option<PathBuf>,
    ) {
        self.set_root(root);
        for (dir, kids) in children {
            if let Some(ix) = self.index_of(&dir) {
                self.expand(ix);
                self.insert_children(&dir, kids);
            }
        }
        let existing: HashSet<&PathBuf> = self.rows.iter().map(|r| &r.entry.path).collect();
        self.selected = selected
            .into_iter()
            .filter(|p| existing.contains(p))
            .collect();
        self.cursor = cursor.and_then(|p| self.index_of(&p));
        self.anchor = self.cursor;
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn index_of(&self, path: &Path) -> Option<usize> {
        self.rows.iter().position(|r| r.entry.path == path)
    }

    /// 展開した行の直後に子を差し込む。行が既に閉じられていたら何もしない。
    pub fn insert_children(&mut self, parent: &Path, children: Vec<Entry>) {
        let Some(ix) = self.index_of(parent) else {
            return;
        };
        if !self.rows[ix].expanded
            || self
                .rows
                .get(ix + 1)
                .is_some_and(|r| r.depth > self.rows[ix].depth)
        {
            return;
        }
        let depth = self.rows[ix].depth + 1;
        let cursor_path = self.cursor_path();
        let new_rows = children.into_iter().map(|e| Row {
            entry: Rc::new(e),
            depth,
            expanded: false,
        });
        self.rows.splice(ix + 1..ix + 1, new_rows);
        self.restore_cursor(cursor_path);
    }

    /// 行を展開済みにする。中身の読み込みが必要なら `true`。
    pub fn expand(&mut self, ix: usize) -> bool {
        match self.rows.get_mut(ix) {
            Some(row) if row.entry.is_dir() && !row.expanded => {
                row.expanded = true;
                true
            }
            _ => false,
        }
    }

    /// 行を閉じて子孫の行を取り除く。子孫の選択も外す。
    pub fn collapse(&mut self, ix: usize) {
        let Some(row) = self.rows.get_mut(ix) else {
            return;
        };
        if !row.expanded {
            return;
        }
        row.expanded = false;
        let depth = row.depth;
        let end = self.rows[ix + 1..]
            .iter()
            .position(|r| r.depth <= depth)
            .map_or(self.rows.len(), |p| ix + 1 + p);
        for removed in self.rows.drain(ix + 1..end) {
            self.selected.remove(&removed.entry.path);
        }
        if let Some(c) = self.cursor
            && c > ix
        {
            self.cursor = Some(if c < end { ix } else { c - (end - ix - 1) });
        }
        self.anchor = self.cursor;
    }

    /// 親の行の位置（最上位なら `None`）。
    pub fn parent_of(&self, ix: usize) -> Option<usize> {
        let depth = self.rows.get(ix)?.depth;
        if depth == 0 {
            return None;
        }
        self.rows[..ix].iter().rposition(|r| r.depth < depth)
    }

    /// クリックでの選択。`toggle` は ⌘、`extend` は Shift。
    pub fn click(&mut self, ix: usize, toggle: bool, extend: bool) {
        if ix >= self.rows.len() {
            return;
        }
        if extend {
            self.select_range_to(ix);
            return;
        }
        let path = self.rows[ix].entry.path.clone();
        if toggle {
            if !self.selected.remove(&path) {
                self.selected.insert(path);
            }
        } else {
            self.selected.clear();
            self.selected.insert(path);
        }
        self.cursor = Some(ix);
        self.anchor = Some(ix);
    }

    /// カーソルを `delta` 行動かす。`extend` なら起点から範囲選択する。
    pub fn move_cursor(&mut self, delta: isize, extend: bool) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let next = match self.cursor {
            None if delta >= 0 => 0,
            None => last,
            Some(c) => c.saturating_add_signed(delta).min(last),
        };
        if extend {
            self.select_range_to(next);
        } else {
            self.click(next, false, false);
        }
    }

    pub fn select_all(&mut self) {
        self.selected = self.rows.iter().map(|r| r.entry.path.clone()).collect();
    }

    /// 選択中の項目を表示順で返す。
    pub fn selection(&self) -> Vec<Rc<Entry>> {
        self.rows
            .iter()
            .filter(|r| self.selected.contains(&r.entry.path))
            .map(|r| r.entry.clone())
            .collect()
    }

    pub fn is_selected(&self, ix: usize) -> bool {
        self.rows
            .get(ix)
            .is_some_and(|r| self.selected.contains(&r.entry.path))
    }

    fn select_range_to(&mut self, ix: usize) {
        if self.rows.is_empty() {
            return;
        }
        // 行が入れ替わった直後でも範囲外にならないよう、行数に収める
        let last = self.rows.len() - 1;
        let ix = ix.min(last);
        let anchor = self.anchor.unwrap_or(ix).min(last);
        let (a, b) = if anchor <= ix {
            (anchor, ix)
        } else {
            (ix, anchor)
        };
        self.selected = self.rows[a..=b]
            .iter()
            .map(|r| r.entry.path.clone())
            .collect();
        self.cursor = Some(ix);
        self.anchor = Some(anchor);
    }

    fn cursor_path(&self) -> Option<PathBuf> {
        self.cursor
            .and_then(|c| self.rows.get(c))
            .map(|r| r.entry.path.clone())
    }

    fn restore_cursor(&mut self, path: Option<PathBuf>) {
        let anchor_path = self
            .anchor
            .and_then(|a| self.rows.get(a))
            .map(|r| r.entry.path.clone());
        self.cursor = path.and_then(|p| self.index_of(&p));
        self.anchor = anchor_path.and_then(|p| self.index_of(&p)).or(self.cursor);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fc_core::listing::EntryKind;

    fn entry(path: &str, dir: bool) -> Entry {
        let name = path.rsplit('/').next().unwrap().to_owned();
        Entry {
            path: PathBuf::from(path),
            display_name: name.clone(),
            name,
            tags: Vec::new(),
            kind: if dir { EntryKind::Dir } else { EntryKind::File },
            size: None,
            modified: None,
            auto_tag: false,
        }
    }

    fn names(t: &Tree) -> Vec<(usize, String)> {
        t.rows
            .iter()
            .map(|r| (r.depth, r.entry.name.clone()))
            .collect()
    }

    fn sample() -> Tree {
        let mut t = Tree::default();
        t.set_root(vec![
            entry("/a", true),
            entry("/b", false),
            entry("/c", true),
        ]);
        t
    }

    #[test]
    fn expand_and_collapse() {
        let mut t = sample();
        assert!(t.expand(0));
        assert!(!t.expand(1)); // ファイルは展開しない
        t.insert_children(
            Path::new("/a"),
            vec![entry("/a/x", true), entry("/a/y", false)],
        );
        assert!(t.expand(1));
        t.insert_children(Path::new("/a/x"), vec![entry("/a/x/z", false)]);
        assert_eq!(
            names(&t),
            [
                (0, "a".into()),
                (1, "x".into()),
                (2, "z".into()),
                (1, "y".into()),
                (0, "b".into()),
                (0, "c".into())
            ]
        );
        assert_eq!(t.parent_of(2), Some(1));
        assert_eq!(t.parent_of(3), Some(0));
        assert_eq!(t.parent_of(4), None);

        t.click(4, false, false); // b を選択
        t.collapse(0);
        assert_eq!(
            names(&t),
            [(0, "a".into()), (0, "b".into()), (0, "c".into())]
        );
        assert_eq!(t.cursor, Some(1)); // b に追従
    }

    #[test]
    fn late_children_for_collapsed_row_are_ignored() {
        let mut t = sample();
        t.expand(0);
        t.collapse(0);
        t.insert_children(Path::new("/a"), vec![entry("/a/x", false)]);
        assert_eq!(t.len(), 3);
    }

    #[test]
    fn selection() {
        let mut t = sample();
        t.click(0, false, false);
        t.click(2, true, false);
        assert_eq!(t.selection().len(), 2);
        t.click(2, true, false);
        assert_eq!(t.selection().len(), 1);
        // ⌘クリックで起点が 2 に移るので、Shift クリックで 0..=2
        t.click(0, false, true);
        assert_eq!(t.selection().len(), 3);
        t.move_cursor(1, false);
        assert_eq!(t.cursor, Some(1));
        assert!(t.is_selected(1) && !t.is_selected(0));
        t.move_cursor(-5, true);
        assert_eq!(t.selection().len(), 2);
        t.select_all();
        assert_eq!(t.selection().len(), 3);
    }

    #[test]
    fn restore_keeps_expansion_and_selection() {
        let mut t = Tree::default();
        let selected: HashSet<PathBuf> = ["/a/x", "/gone"].iter().map(PathBuf::from).collect();
        t.restore(
            vec![entry("/a", true), entry("/b", false)],
            vec![
                (PathBuf::from("/a"), vec![entry("/a/x", true)]),
                (PathBuf::from("/a/x"), vec![entry("/a/x/z", false)]),
            ],
            selected,
            Some(PathBuf::from("/a/x")),
        );
        assert_eq!(
            names(&t),
            [
                (0, "a".into()),
                (1, "x".into()),
                (2, "z".into()),
                (0, "b".into())
            ]
        );
        assert_eq!(t.selection().len(), 1);
        assert_eq!(t.cursor, Some(1));
    }

    #[test]
    fn collapse_drops_hidden_selection() {
        let mut t = sample();
        t.expand(0);
        t.insert_children(Path::new("/a"), vec![entry("/a/x", false)]);
        t.click(1, false, false);
        t.collapse(0);
        assert!(t.selected.is_empty());
        assert_eq!(t.cursor, Some(0));
    }
}
