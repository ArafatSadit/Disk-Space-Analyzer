//! Baobab-style expandable tree: Folder (with inline % pill) | Size | Contents | Modified.

use crate::scanner::{Node, ScanTree, NONE};
use crate::util::{fmt_count, fmt_rel_date, fmt_size};
use crate::{select_node, show_context_menu, State, Ui};
use gtk::prelude::*;
use gtk::{gio, glib};
use gtk4 as gtk;
use std::cmp::Ordering;
use std::rc::Rc;

fn idx_of_obj(o: &glib::Object) -> Option<u32> {
    o.downcast_ref::<glib::BoxedAnyObject>().map(|b| *b.borrow::<u32>())
}

fn row_of(item: &gtk::ListItem) -> Option<gtk::TreeListRow> {
    item.item().and_downcast::<gtk::TreeListRow>()
}

fn idx_of_row(row: &gtk::TreeListRow) -> Option<u32> {
    row.item().as_ref().and_then(idx_of_obj)
}

fn with_node<R>(state: &State, idx: u32, f: impl FnOnce(&ScanTree, &Node) -> R) -> Option<R> {
    let st = state.borrow();
    let tree = st.tree.as_ref()?;
    Some(f(tree, tree.node(idx)))
}

fn parent_total(t: &ScanTree, n: &Node) -> u64 {
    if n.parent == NONE { n.size } else { t.node(n.parent).size }.max(1)
}

/// Right-click on any cell selects its row and opens the context menu.
fn attach_menu(widget: &impl IsA<gtk::Widget>, item: &gtk::ListItem, state: &State, ui: &Rc<Ui>) {
    let g = gtk::GestureClick::builder().button(3).build();
    let weak_item = item.downgrade();
    let weak_widget = widget.upcast_ref::<gtk::Widget>().downgrade();
    let (state, ui) = (Rc::clone(state), Rc::clone(ui));
    g.connect_pressed(move |_, _, x, y| {
        let (Some(item), Some(w)) = (weak_item.upgrade(), weak_widget.upgrade()) else { return };
        let Some(idx) = row_of(&item).as_ref().and_then(idx_of_row) else { return };
        select_node(&state, &ui, idx, true);
        show_context_menu(&ui, &w, x, y);
    });
    widget.add_controller(g);
}

fn column(title: &str, factory: gtk::SignalListItemFactory, sorter: gtk::CustomSorter, expand: bool, width: i32) -> gtk::ColumnViewColumn {
    let c = gtk::ColumnViewColumn::new(Some(title), Some(factory));
    c.set_sorter(Some(&sorter));
    c.set_resizable(true);
    c.set_expand(expand);
    if width > 0 {
        c.set_fixed_width(width);
    }
    c
}

fn sorter(state: &State, cmp: fn(&ScanTree, u32, u32) -> Ordering) -> gtk::CustomSorter {
    let state = Rc::clone(state);
    gtk::CustomSorter::new(move |a, b| {
        let (Some(ia), Some(ib)) = (idx_of_obj(a), idx_of_obj(b)) else {
            return gtk::Ordering::Equal;
        };
        let st = state.borrow();
        let Some(t) = &st.tree else { return gtk::Ordering::Equal };
        cmp(t, ia, ib).into()
    })
}

fn name_factory(state: &State, ui: &Rc<Ui>) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    {
        let (state, ui) = (Rc::clone(state), Rc::clone(ui));
        f.connect_setup(move |_, o| {
            let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
            let exp = gtk::TreeExpander::new();
            let b = gtk::Box::builder().spacing(8).build();

            let bar = gtk::ProgressBar::builder()
                .css_classes(["dsa-pct-pill"])
                .valign(gtk::Align::Center)
                .build();
            let pct_label = gtk::Label::builder()
                .css_classes(["numeric", "dsa-pct-label"])
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .can_target(false)
                .build();
            let overlay = gtk::Overlay::builder().child(&bar).valign(gtk::Align::Center).build();
            overlay.add_overlay(&pct_label);

            let name_label = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();

            b.append(&overlay);
            b.append(&name_label);
            exp.set_child(Some(&b));
            item.set_child(Some(&exp));
            attach_menu(&exp, item, &state, &ui);
        });
    }
    let state = Rc::clone(state);
    f.connect_bind(move |_, o| {
        let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
        let Some(exp) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
        let Some(row) = row_of(item) else { return };
        exp.set_list_row(Some(&row));
        let Some(idx) = idx_of_row(&row) else { return };
        let Some(b) = exp.child().and_downcast::<gtk::Box>() else { return };
        let Some(overlay) = b.first_child().and_downcast::<gtk::Overlay>() else { return };
        let Some(bar) = overlay.child().and_downcast::<gtk::ProgressBar>() else { return };
        let Some(pct_label) = overlay.last_child().and_downcast::<gtk::Label>() else { return };
        let Some(name_label) = b.last_child().and_downcast::<gtk::Label>() else { return };
        with_node(&state, idx, |t, n| {
            let frac = (n.size as f64 / parent_total(t, n) as f64).clamp(0.0, 1.0);
            bar.set_fraction(frac);
            let pct = frac * 100.0;
            let text = if pct >= 99.95 {
                "100%".into()
            } else {
                format!("{pct:.1}%")
            };
            pct_label.set_text(&text);
            name_label.set_text(t.name(idx));
        });
    });
    f
}

fn text_factory(state: &State, ui: &Rc<Ui>, xalign: f32, text: fn(&ScanTree, u32) -> String) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    {
        let (state, ui) = (Rc::clone(state), Rc::clone(ui));
        f.connect_setup(move |_, o| {
            let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
            let l = gtk::Label::builder().xalign(xalign).css_classes(["numeric"]).build();
            item.set_child(Some(&l));
            attach_menu(&l, item, &state, &ui);
        });
    }
    let state = Rc::clone(state);
    f.connect_bind(move |_, o| {
        let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
        let Some(idx) = row_of(item).as_ref().and_then(idx_of_row) else { return };
        let Some(l) = item.child().and_downcast::<gtk::Label>() else { return };
        if let Some(s) = with_node(&state, idx, |t, _| text(t, idx)) {
            l.set_text(&s);
        }
    });
    f
}

pub fn setup(state: &State, ui: &Rc<Ui>) {
    let view = &ui.tree_view;

    let name = column("Folder", name_factory(state, ui), sorter(state, |t, a, b| t.name(a).to_lowercase().cmp(&t.name(b).to_lowercase())), true, 0);
    let size = column("Size", text_factory(state, ui, 1.0, |t, i| fmt_size(t.node(i).size)), sorter(state, |t, a, b| t.node(a).size.cmp(&t.node(b).size)), false, 88);
    let contents = column("Contents", text_factory(state, ui, 1.0, |t, i| {
        let n = t.node(i);
        if n.is_dir {
            let c = n.item_count.saturating_sub(1) as u64;
            format!("{} {}", fmt_count(c), if c == 1 { "item" } else { "items" })
        } else {
            String::new()
        }
    }), sorter(state, |t, a, b| t.node(a).item_count.cmp(&t.node(b).item_count)), false, 118);
    let modified = column("Modified", text_factory(state, ui, 1.0, |t, i| fmt_rel_date(t.node(i).mtime)), sorter(state, |t, a, b| t.node(a).mtime.cmp(&t.node(b).mtime)), false, 84);

    for c in [&name, &size, &contents, &modified] {
        view.append_column(c);
    }
    view.sort_by_column(Some(&size), gtk::SortType::Descending);

    // Double-click / Enter toggles a folder open.
    let ui2 = Rc::clone(ui);
    view.connect_activate(move |_, pos| {
        let row = ui2.selection.borrow().as_ref().and_then(|s| s.item(pos)).and_downcast::<gtk::TreeListRow>();
        if let Some(row) = row {
            if row.is_expandable() {
                row.set_expanded(!row.is_expanded());
            }
        }
    });
}

fn collect_expanded(model: &gtk::TreeListModel) -> Vec<u32> {
    fn walk(row: &gtk::TreeListRow, out: &mut Vec<u32>) {
        if !row.is_expanded() {
            return;
        }
        if let Some(idx) = idx_of_row(row) {
            out.push(idx);
        }
        if let Some(children) = row.children() {
            for i in 0..children.n_items() {
                if let Some(child_row) = row.child_row(i) {
                    walk(&child_row, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    for i in 0..model.n_items() {
        if let Some(row) = model.row(i) {
            walk(&row, &mut out);
        }
    }
    out
}

pub fn restore_expanded(state: &State, ui: &Rc<Ui>, expanded: &[u32]) {
    let Some(model) = ui.tree_model.borrow().clone() else { return };
    let chains: Vec<Vec<u32>> = {
        let st = state.borrow();
        let Some(tree) = st.tree.as_ref() else { return };
        expanded.iter().map(|&target| tree.ancestors(target)).collect()
    };
    let set: std::collections::HashSet<u32> = expanded.iter().copied().collect();
    for chain in chains {
        let Some(&target) = chain.last() else { continue };
        let Some(mut row) = model.row(0) else { continue };
        for &idx in chain.iter().skip(1) {
            if set.contains(&idx) || idx == target {
                row.set_expanded(true);
            }
            let Some(children) = row.children() else { break };
            let pos = (0..children.n_items()).find(|&i| children.item(i).as_ref().and_then(idx_of_obj) == Some(idx));
            let Some(next) = pos.and_then(|p| row.child_row(p)) else { break };
            row = next;
        }
        if set.contains(&target) {
            row.set_expanded(true);
        }
    }
}

/// Builds a fresh tree model from `state.tree` and expands the root.
pub fn rebuild(state: &State, ui: &Rc<Ui>) {
    let prev_expanded = ui
        .tree_model
        .borrow()
        .as_ref()
        .map(collect_expanded)
        .unwrap_or_default();
    let root_store = gio::ListStore::new::<glib::BoxedAnyObject>();
    root_store.append(&glib::BoxedAnyObject::new(0u32));

    let st = Rc::clone(state);
    let model = gtk::TreeListModel::new(root_store, false, false, move |obj| {
        let idx = idx_of_obj(obj)?;
        let s = st.borrow();
        let tree = s.tree.as_ref()?;
        let node = tree.node(idx);
        if !node.is_dir || node.first_child == NONE {
            return None;
        }
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let items: Vec<glib::BoxedAnyObject> = tree.children(idx).map(glib::BoxedAnyObject::new).collect();
        store.extend_from_slice(&items);
        Some(store.upcast())
    });

    let row_sorter = gtk::TreeListRowSorter::new(ui.tree_view.sorter());
    let sorted = gtk::SortListModel::new(Some(model.clone()), Some(row_sorter));
    let selection = gtk::SingleSelection::new(Some(sorted));
    {
        let (state, ui) = (Rc::clone(state), Rc::clone(ui));
        selection.connect_selected_notify(move |s| {
            let idx = s.selected_item().and_downcast::<gtk::TreeListRow>().as_ref().and_then(idx_of_row);
            if let Some(idx) = idx {
                select_node(&state, &ui, idx, false);
            }
        });
    }
    ui.tree_view.set_model(Some(&selection));
    *ui.tree_model.borrow_mut() = Some(model.clone());
    *ui.selection.borrow_mut() = Some(selection);
    if let Some(row) = model.row(0) {
        row.set_expanded(true);
    }
    if !prev_expanded.is_empty() {
        restore_expanded(state, ui, &prev_expanded);
    }
}

/// Expands every ancestor of `target`, then selects and scrolls to its row.
pub fn reveal(state: &State, ui: &Rc<Ui>, target: u32) {
    let Some(model) = ui.tree_model.borrow().clone() else { return };
    let chain = match &state.borrow().tree {
        Some(t) => t.ancestors(target),
        None => return,
    };
    let Some(mut row) = model.row(0) else { return };
    for &idx in chain.iter().skip(1) {
        row.set_expanded(true);
        let Some(children) = row.children() else { return };
        let pos = (0..children.n_items()).find(|&i| children.item(i).as_ref().and_then(idx_of_obj) == Some(idx));
        let Some(next) = pos.and_then(|p| row.child_row(p)) else { return };
        row = next;
    }
    let Some(sel) = ui.selection.borrow().clone() else { return };
    for i in 0..sel.n_items() {
        if sel.item(i).and_downcast::<gtk::TreeListRow>().is_some_and(|r| r == row) {
            if sel.selected() != i {
                sel.set_selected(i);
            }
            ui.tree_view.scroll_to(i, None::<&gtk::ColumnViewColumn>, gtk::ListScrollFlags::FOCUS, None);
            break;
        }
    }
}
