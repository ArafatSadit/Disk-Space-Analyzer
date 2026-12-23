//! Parallel filesystem scanner that produces a compact, arena-backed tree.
//!
//! Memory layout notes (matters on multi-million-file scans):
//! * all names live in one shared `String` arena (no per-node allocation),
//! * children are an intrusive singly linked list (`first_child`/`next_sibling`)
//!   instead of a `Vec<u32>` per node,
//! * every entry is `stat`ed exactly once, inside jwalk's worker threads.

use jwalk::{ClientState, WalkDirGeneric};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Sentinel for "no node".
pub const NONE: u32 = u32::MAX;

#[derive(Debug, Clone)]
pub struct VolumeInfo {
    pub total: u64,
    pub free: u64,
    pub fs_type: String,
}

#[derive(Debug, Clone)]
pub struct Node {
    /// Allocated space in bytes (`st_blocks * 512`), including descendants.
    pub size: u64,
    /// Logical length (`st_size`), including descendants.
    pub apparent_size: u64,
    /// Last modification time (Unix seconds).
    pub mtime: i64,
    /// Number of nodes in this subtree, including itself.
    pub item_count: u32,
    pub parent: u32,
    pub first_child: u32,
    pub next_sibling: u32,
    name_off: u32,
    name_len: u16,
    pub is_dir: bool,
}

/// What was removed by [`ScanTree::detach`], so it can be put back on undo.
#[derive(Debug, Clone, Copy)]
pub struct Detached {
    pub idx: u32,
    pub parent: u32,
    size: u64,
    apparent: u64,
    items: u32,
}

#[derive(Debug)]
pub struct ScanTree {
    pub root_path: PathBuf,
    names: String,
    nodes: Vec<Node>,
    pub skipped_errors: u64,
    pub hardlinks_deduped: u64,
}

pub struct Children<'a> {
    nodes: &'a [Node],
    cur: u32,
}

impl Iterator for Children<'_> {
    type Item = u32;
    #[inline]
    fn next(&mut self) -> Option<u32> {
        if self.cur == NONE {
            return None;
        }
        let out = self.cur;
        self.cur = self.nodes[out as usize].next_sibling;
        Some(out)
    }
}

impl ScanTree {
    #[inline]
    pub fn node(&self, idx: u32) -> &Node {
        &self.nodes[idx as usize]
    }

    #[inline]
    pub fn name(&self, idx: u32) -> &str {
        let n = &self.nodes[idx as usize];
        let start = n.name_off as usize;
        &self.names[start..start + n.name_len as usize]
    }

    #[inline]
    pub fn children(&self, idx: u32) -> Children<'_> {
        Children {
            nodes: &self.nodes,
            cur: self.nodes[idx as usize].first_child,
        }
    }

    /// Rebuilds the absolute path by walking the parent chain.
    pub fn node_path(&self, idx: u32) -> PathBuf {
        let mut parts = Vec::new();
        let mut cur = idx;
        while cur != 0 && cur != NONE {
            parts.push(cur);
            cur = self.node(cur).parent;
        }
        let mut path = self.root_path.clone();
        for i in parts.into_iter().rev() {
            path.push(self.name(i));
        }
        path
    }

    /// Node indices from the root down to `idx` (inclusive).
    pub fn ancestors(&self, idx: u32) -> Vec<u32> {
        let mut chain = Vec::new();
        let mut cur = idx;
        while cur != NONE {
            chain.push(cur);
            cur = self.node(cur).parent;
        }
        chain.reverse();
        chain
    }

    /// Unlinks a node from its parent and subtracts its totals from every ancestor.
    pub fn detach(&mut self, idx: u32) -> Option<Detached> {
        let parent = self.nodes[idx as usize].parent;
        if parent == NONE {
            return None;
        }
        let next = self.nodes[idx as usize].next_sibling;
        let first = self.nodes[parent as usize].first_child;
        if first == idx {
            self.nodes[parent as usize].first_child = next;
        } else {
            let mut cur = first;
            while cur != NONE {
                let after = self.nodes[cur as usize].next_sibling;
                if after == idx {
                    self.nodes[cur as usize].next_sibling = next;
                    break;
                }
                cur = after;
            }
        }
        self.nodes[idx as usize].next_sibling = NONE;

        let n = &self.nodes[idx as usize];
        let d = Detached {
            idx,
            parent,
            size: n.size,
            apparent: n.apparent_size,
            items: n.item_count,
        };
        let mut p = parent;
        while p != NONE {
            let a = &mut self.nodes[p as usize];
            a.size = a.size.saturating_sub(d.size);
            a.apparent_size = a.apparent_size.saturating_sub(d.apparent);
            a.item_count = a.item_count.saturating_sub(d.items);
            p = a.parent;
        }
        Some(d)
    }

    /// Reverts [`detach`](Self::detach).
    pub fn reattach(&mut self, d: Detached) {
        if self.children(d.parent).any(|c| c == d.idx) {
            return;
        }
        let first = self.nodes[d.parent as usize].first_child;
        self.nodes[d.idx as usize].next_sibling = first;
        self.nodes[d.parent as usize].first_child = d.idx;
        let mut p = d.parent;
        while p != NONE {
            let a = &mut self.nodes[p as usize];
            a.size = a.size.saturating_add(d.size);
            a.apparent_size = a.apparent_size.saturating_add(d.apparent);
            a.item_count = a.item_count.saturating_add(d.items);
            p = a.parent;
        }
    }
}

pub enum ScanMsg {
    Volume(Option<VolumeInfo>),
    Progress { files: u64, bytes: u64 },
    Finished(Result<ScanTree, String>),
}

/// Everything we need from one `stat`, captured in the worker threads.
#[derive(Debug, Clone, Copy)]
struct Meta {
    dev: u64,
    ino: u64,
    nlink: u64,
    blocks: u64,
    len: u64,
    mtime: i64,
    is_dir: bool,
}

impl Meta {
    fn from_fs(m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            nlink: m.nlink(),
            blocks: m.blocks(),
            len: m.len(),
            mtime: m.mtime(),
            is_dir: m.is_dir(),
        }
    }
}

#[derive(Debug, Default)]
struct Probe;

impl ClientState for Probe {
    type ReadDirState = ();
    type DirEntryState = Option<Meta>;
}

pub fn scan_directory(
    root_path: &Path,
    one_file_system: bool,
    cancel: &Arc<AtomicBool>,
    tx: &async_channel::Sender<ScanMsg>,
) -> Option<ScanTree> {
    let root_meta = match fs::symlink_metadata(root_path) {
        Ok(m) => m,
        Err(e) => {
            let _ = tx.send_blocking(ScanMsg::Finished(Err(format!(
                "Cannot access {}: {}",
                root_path.display(),
                e
            ))));
            return None;
        }
    };
    let root = Meta::from_fs(&root_meta);

    let root_name = root_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| root_path.display().to_string());
    let mut names = String::with_capacity(1 << 20);
    names.push_str(&root_name);

    let mut nodes: Vec<Node> = Vec::with_capacity(1 << 16);
    nodes.push(Node {
        size: root.blocks * 512,
        apparent_size: root.len,
        mtime: root.mtime,
        item_count: 1,
        parent: NONE,
        first_child: NONE,
        next_sibling: NONE,
        name_off: 0,
        name_len: u16::try_from(root_name.len()).unwrap_or(0),
        is_dir: root.is_dir,
    });

    let mut skipped_errors = 0u64;
    let mut hardlinks_deduped = 0u64;

    if root.is_dir {
        // Directory path -> node index. Only directories are stored, and the map is
        // dropped when the scan ends. Lookups use `parent_path()`, so plain files
        // never need a PathBuf allocation.
        let mut dir_map: FxHashMap<Box<Path>, u32> = FxHashMap::default();
        dir_map.insert(root_path.to_path_buf().into_boxed_path(), 0);
        let mut seen_inodes: FxHashSet<(u64, u64)> = FxHashSet::default();
        let mut files_seen = 0u64;
        let mut bytes_seen = 0u64;

        let root_dev = root.dev;
        let cancel_walk = Arc::clone(cancel);
        let walker = WalkDirGeneric::<Probe>::new(root_path)
            .min_depth(1)
            .skip_hidden(false)
            .follow_links(false)
            .process_read_dir(move |_depth, _path, _state, children| {
                if cancel_walk.load(Ordering::Relaxed) {
                    children.clear();
                    return;
                }
                for entry in children.iter_mut().flatten() {
                    match entry.metadata() {
                        Ok(m) => {
                            let meta = Meta::from_fs(&m);
                            if one_file_system && meta.dev != root_dev {
                                entry.read_children = None;
                            }
                            entry.client_state = Some(meta);
                        }
                        Err(_) => entry.read_children = None,
                    }
                }
            });

        for entry_res in walker {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let Ok(entry) = entry_res else {
                skipped_errors += 1;
                continue;
            };
            let Some(meta) = entry.client_state else {
                skipped_errors += 1;
                continue;
            };
            // Mount points of other filesystems are left out entirely.
            if one_file_system && meta.dev != root_dev {
                continue;
            }
            let Some(&parent_idx) = dir_map.get(entry.parent_path()) else {
                continue;
            };

            let name = entry.file_name().to_string_lossy();
            let (Ok(off), Ok(len), Ok(idx)) = (
                u32::try_from(names.len()),
                u16::try_from(name.len()),
                u32::try_from(nodes.len()),
            ) else {
                skipped_errors += 1;
                continue;
            };
            if idx == NONE {
                skipped_errors += 1;
                continue;
            }
            names.push_str(&name);

            let counted = if !meta.is_dir && meta.nlink > 1 && !seen_inodes.insert((meta.dev, meta.ino))
            {
                hardlinks_deduped += 1;
                false
            } else {
                true
            };
            let (size, apparent) = if counted {
                (meta.blocks * 512, meta.len)
            } else {
                (0, 0)
            };

            let first = nodes[parent_idx as usize].first_child;
            nodes.push(Node {
                size,
                apparent_size: apparent,
                mtime: meta.mtime,
                item_count: 1,
                parent: parent_idx,
                first_child: NONE,
                next_sibling: first,
                name_off: off,
                name_len: len,
                is_dir: meta.is_dir,
            });
            nodes[parent_idx as usize].first_child = idx;

            if meta.is_dir {
                dir_map.insert(entry.path().into_boxed_path(), idx);
            }

            files_seen += 1;
            bytes_seen += size;
            if files_seen & 0x1FFF == 0 {
                let _ = tx.send_blocking(ScanMsg::Progress {
                    files: files_seen,
                    bytes: bytes_seen,
                });
            }
        }

        if cancel.load(Ordering::Relaxed) {
            return None;
        }

        // Parents always precede their children in `nodes`, so a single reverse
        // pass rolls sizes and counts up in O(N).
        for idx in (1..nodes.len()).rev() {
            let (size, apparent, count, parent) = {
                let n = &nodes[idx];
                (n.size, n.apparent_size, n.item_count, n.parent)
            };
            let p = &mut nodes[parent as usize];
            p.size = p.size.saturating_add(size);
            p.apparent_size = p.apparent_size.saturating_add(apparent);
            p.item_count = p.item_count.saturating_add(count);
        }
    }

    nodes.shrink_to_fit();
    names.shrink_to_fit();
    Some(ScanTree {
        root_path: root_path.to_path_buf(),
        names,
        nodes,
        skipped_errors,
        hardlinks_deduped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(path: &Path) -> ScanTree {
        let (tx, _rx) = async_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        scan_directory(path, true, &cancel, &tx).expect("scan")
    }

    #[test]
    fn scans_aggregates_and_undoes() {
        let root = std::env::temp_dir().join(format!("cairn-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/one.bin"), vec![1u8; 10_000]).unwrap();
        fs::write(root.join("a/b/two.bin"), vec![2u8; 20_000]).unwrap();
        fs::hard_link(root.join("a/one.bin"), root.join("link.bin")).unwrap();

        let mut tree = scan(&root);
        // root, a, b, one.bin, two.bin, link.bin
        assert_eq!(tree.node(0).item_count, 6);
        assert_eq!(tree.hardlinks_deduped, 1);
        assert_eq!(tree.node(0).apparent_size >= 30_000, true);

        let a = tree.children(0).find(|&i| tree.name(i) == "a").unwrap();
        let b = tree.children(a).find(|&i| tree.name(i) == "b").unwrap();
        assert_eq!(tree.node_path(b), root.join("a/b"));
        assert_eq!(tree.ancestors(b), vec![0, a, b]);

        let before = tree.node(0).size;
        let d = tree.detach(b).unwrap();
        assert!(tree.node(0).size < before);
        assert_eq!(tree.node(0).item_count, 4);
        assert!(tree.children(a).all(|i| i != b));

        tree.reattach(d);
        tree.reattach(d); // idempotent
        assert_eq!(tree.node(0).size, before);
        assert_eq!(tree.node(0).item_count, 6);
        assert!(tree.children(a).any(|i| i == b));

        let _ = fs::remove_dir_all(&root);
    }
}
