mod chart;
mod home;
mod scanner;
mod treeview;
mod util;

use adw::prelude::*;
use chart::{ChartKind, Hit, KidsCache};
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use libadwaita as adw;
use scanner::{scan_directory, Detached, ScanMsg, ScanTree, VolumeInfo, NONE};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use util::{default_path, fmt_count, fmt_size, install_css, query_volume, set_font_scale, sharing_note};

const APP_ID: &str = "io.github.kalpurush.DiskSpaceAnalyzer";

struct AppState {
    tree: Option<ScanTree>,
    root_path: PathBuf,
    cancel_flag: Option<Arc<AtomicBool>>,
    scan_id: u64,
    volume: Option<VolumeInfo>,
    banner_dismissed: bool,
    /// Row selected in the tree / sector selected in the chart.
    selected: u32,
    /// Folder shown as the centre of the chart.
    chart_root: u32,
}

struct ChartState {
    kind: ChartKind,
    arcs: Vec<chart::ArcSeg>,
    arcs_root: u32,
    rects: Vec<chart::TRect>,
    rects_key: (u32, i32, i32),
    cache: KidsCache,
    hover: Option<Hit>,
}

impl ChartState {
    fn invalidate(&mut self) {
        self.arcs_root = NONE;
        self.rects_key = (NONE, 0, 0);
        self.cache.clear();
        self.hover = None;
    }
}

struct Ui {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    title: adw::WindowTitle,
    home_btn: gtk::Button,
    rescan_btn: gtk::Button,
    banner: adw::Banner,
    stack: gtk::Stack,
    scan_page: adw::StatusPage,
    error_page: adw::StatusPage,
    home_group: adw::PreferencesGroup,
    home_rows: RefCell<Vec<adw::ActionRow>>,
    tree_view: gtk::ColumnView,
    tree_model: RefCell<Option<gtk::TreeListModel>>,
    selection: RefCell<Option<gtk::SingleSelection>>,
    chart: Rc<RefCell<ChartState>>,
    chart_area: gtk::DrawingArea,
    chart_label: gtk::Label,
    context_menu: gio::Menu,
    item_actions: Vec<gio::SimpleAction>,
}

type State = Rc<RefCell<AppState>>;

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_activate(|app| match app.active_window() {
        Some(w) => w.present(),
        None => build_ui(app, None),
    });
    app.connect_open(|app, files, _| build_ui(app, files.first().and_then(|f| f.path())));
    app.run()
}

// ───────────────────────────── construction ─────────────────────────────

fn build_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let charts = gio::Menu::new();
    charts.append(Some("Rings Chart"), Some("win.chart::rings"));
    charts.append(Some("Treemap Chart"), Some("win.chart::treemap"));
    menu.append_section(None, &charts);
    let text = gio::Menu::new();
    text.append(Some("Larger Text"), Some("win.text-larger"));
    text.append(Some("Smaller Text"), Some("win.text-smaller"));
    text.append(Some("Reset Text Size"), Some("win.text-reset"));
    menu.append_section(None, &text);
    let app = gio::Menu::new();
    app.append(Some("About Disk Space Analyzer"), Some("win.about"));
    app.append(Some("Quit"), Some("app.quit"));
    menu.append_section(None, &app);
    menu
}

fn build_context_menu() -> gio::Menu {
    let m = gio::Menu::new();
    m.append(Some("Open Folder"), Some("win.open-selected"));
    m.append(Some("Copy Path to Clipboard"), Some("win.copy-path"));
    m.append(Some("Move to Trash"), Some("win.trash-selected"));
    m
}

fn build_ui(app: &adw::Application, initial: Option<PathBuf>) {
    install_css();
    gtk::Window::set_default_icon_name(APP_ID);

    // Header bar
    let title = adw::WindowTitle::new("Disk Space Analyzer", "");
    let home_btn = gtk::Button::builder()
        .icon_name("go-previous-symbolic")
        .tooltip_text("Devices & Locations (Alt+Home)")
        .action_name("win.home")
        .visible(false)
        .build();
    let rescan_btn = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Rescan (F5)")
        .action_name("win.rescan")
        .visible(false)
        .build();
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Main Menu")
        .primary(true)
        .menu_model(&build_menu())
        .build();
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    header.pack_start(&home_btn);
    header.pack_end(&menu_btn);
    header.pack_end(&rescan_btn);

    let banner = adw::Banner::builder().button_label("Dismiss").build();

    // Home page: Devices & Locations
    let scan_folder_btn = gtk::Button::builder()
        .label("Scan Folder…")
        .action_name("win.open-folder")
        .valign(gtk::Align::Center)
        .build();
    let home_group = adw::PreferencesGroup::builder()
        .title("Devices &amp; Locations")
        .description("Choose a location to see what is using its space.")
        .header_suffix(&scan_folder_btn)
        .build();
    let home_clamp = adw::Clamp::builder()
        .maximum_size(700)
        .tightening_threshold(500)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .child(&home_group)
        .build();
    let home_page = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&home_clamp)
        .build();

    // Results page: tree on the left, chart + bottom switcher pill on the right
    let tree_view = gtk::ColumnView::builder()
        .css_classes(["dsa-tree"])
        .show_row_separators(false)
        .show_column_separators(false)
        .build();
    let tree_scroll = gtk::ScrolledWindow::builder().child(&tree_view).hexpand(true).vexpand(true).build();

    let chart_area = gtk::DrawingArea::builder().hexpand(true).vexpand(true).has_tooltip(true).build();
    let chart_label = gtk::Label::builder()
        .justify(gtk::Justification::Center)
        .wrap(true)
        .max_width_chars(12)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .can_target(false)
        .css_classes(["numeric", "dsa-center-label"])
        .build();
    let overlay = gtk::Overlay::builder().child(&chart_area).vexpand(true).hexpand(true).build();
    overlay.add_overlay(&chart_label);

    let rings_btn = gtk::ToggleButton::builder().label("Rings Chart").build();
    rings_btn.set_detailed_action_name("win.chart::rings");
    let treemap_btn = gtk::ToggleButton::builder().label("Treemap Chart").build();
    treemap_btn.set_detailed_action_name("win.chart::treemap");
    let chart_switcher = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_top(6)
        .margin_bottom(14)
        .css_classes(["linked", "dsa-chart-switch"])
        .build();
    chart_switcher.append(&rings_btn);
    chart_switcher.append(&treemap_btn);

    let chart_pane = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .width_request(300)
        .build();
    chart_pane.append(&overlay);
    chart_pane.append(&chart_switcher);

    let paned = gtk::Paned::builder()
        .orientation(gtk::Orientation::Horizontal)
        .start_child(&tree_scroll)
        .end_child(&chart_pane)
        .position(540)
        .resize_start_child(true)
        .resize_end_child(true)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .build();

    // Scanning / error pages
    let cancel_btn = gtk::Button::builder().label("Cancel").halign(gtk::Align::Center).css_classes(["pill"]).build();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).halign(gtk::Align::Center).build();
    let scan_child = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    scan_child.append(&spinner);
    scan_child.append(&cancel_btn);
    let scan_page = adw::StatusPage::builder().title("Scanning…").child(&scan_child).build();
    let back_btn = gtk::Button::builder()
        .label("Devices & Locations")
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .action_name("win.home")
        .build();
    let error_page = adw::StatusPage::builder().icon_name("dialog-warning-symbolic").child(&back_btn).build();

    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).vexpand(true).build();
    stack.add_named(&home_page, Some("home"));
    stack.add_named(&scan_page, Some("scanning"));
    stack.add_named(&paned, Some("results"));
    stack.add_named(&error_page, Some("error"));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&banner);
    toolbar.set_content(Some(&stack));
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&toolbar));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(1120)
        .default_height(700)
        .width_request(420)
        .height_request(420)
        .content(&toasts)
        .build();

    let mk_action = |name: &str| {
        let a = gio::SimpleAction::new(name, None);
        a.set_enabled(false);
        a
    };
    let item_actions = vec![mk_action("open-selected"), mk_action("copy-path"), mk_action("trash-selected")];

    let state: State = Rc::new(RefCell::new(AppState {
        tree: None,
        root_path: default_path(),
        cancel_flag: None,
        scan_id: 0,
        volume: None,
        banner_dismissed: false,
        selected: NONE,
        chart_root: 0,
    }));
    let chart = Rc::new(RefCell::new(ChartState {
        kind: ChartKind::Rings,
        arcs: Vec::new(),
        arcs_root: NONE,
        rects: Vec::new(),
        rects_key: (NONE, 0, 0),
        cache: KidsCache::default(),
        hover: None,
    }));
    {
        let (state, chart) = (Rc::clone(&state), Rc::clone(&chart));
        chart_area.set_draw_func(move |area, cr, w, h| draw_chart(&state, &chart, area, cr, w, h));
    }

    let ui = Rc::new(Ui {
        window: window.clone(),
        toasts,
        title,
        home_btn,
        rescan_btn,
        banner,
        stack,
        scan_page,
        error_page,
        home_group,
        home_rows: RefCell::new(Vec::new()),
        tree_view,
        tree_model: RefCell::new(None),
        selection: RefCell::new(None),
        chart,
        chart_area,
        chart_label,
        context_menu: build_context_menu(),
        item_actions,
    });

    treeview::setup(&state, &ui);
    wire_chart(&state, &ui);
    wire_misc(&state, &ui, &cancel_btn);
    install_actions(app, &state, &ui);

    window.present();
    match initial {
        Some(path) => start_scan(&state, &ui, path),
        None => go_home(&state, &ui),
    }
}

// ───────────────────────────── chart glue ─────────────────────────────

fn draw_chart(state: &State, chart: &Rc<RefCell<ChartState>>, area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: i32, h: i32) {
    let st = state.borrow();
    let Some(tree) = &st.tree else { return };
    let mut guard = chart.borrow_mut();
    let ch = &mut *guard;
    let c = area.color();
    let fg = (c.red() as f64, c.green() as f64, c.blue() as f64);
    match ch.kind {
        ChartKind::Rings => {
            if ch.arcs_root != st.chart_root {
                ch.arcs = chart::layout_rings(tree, &mut ch.cache, st.chart_root);
                ch.arcs_root = st.chart_root;
            }
            let geo = chart::ring_geo(w as f64, h as f64, chart::levels(&ch.arcs));
            chart::draw_rings(cr, &geo, &ch.arcs, ch.hover, st.selected, fg);
        }
        ChartKind::Treemap => {
            let key = (st.chart_root, w, h);
            if ch.rects_key != key {
                ch.rects = chart::layout_treemap(tree, &mut ch.cache, st.chart_root, w as f64, h as f64);
                ch.rects_key = key;
            }
            let family = area
                .pango_context()
                .font_description()
                .and_then(|d| d.family())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Sans".into());
            chart::draw_treemap(cr, &ch.rects, tree, ch.hover, st.selected, fg, &family);
        }
    }
}

fn chart_hit(state: &State, ui: &Ui, x: f64, y: f64) -> Option<Hit> {
    let st = state.borrow();
    st.tree.as_ref()?;
    let ch = ui.chart.borrow();
    match ch.kind {
        ChartKind::Rings => {
            if ch.arcs_root != st.chart_root {
                return None;
            }
            let geo = chart::ring_geo(ui.chart_area.width() as f64, ui.chart_area.height() as f64, chart::levels(&ch.arcs));
            chart::hit_rings(&geo, &ch.arcs, x, y)
        }
        ChartKind::Treemap => {
            if ch.rects_key.0 != st.chart_root {
                return None;
            }
            chart::hit_treemap(&ch.rects, x, y)
        }
    }
}

fn node_tooltip(t: &ScanTree, idx: u32) -> String {
    let n = t.node(idx);
    let total = if n.parent == NONE { n.size } else { t.node(n.parent).size }.max(1);
    format!("{}\n{} ({:.1}%)", t.name(idx), fmt_size(n.size), n.size as f64 * 100.0 / total as f64)
}

fn wire_chart(state: &State, ui: &Rc<Ui>) {
    let area = &ui.chart_area;

    {
        let (state, ui2) = (Rc::clone(state), Rc::clone(ui));
        area.connect_query_tooltip(move |_, x, y, _, tip| {
            let st = state.borrow();
            let Some(tree) = &st.tree else { return false };
            let idx = match chart_hit(&state, &ui2, x as f64, y as f64) {
                Some(Hit::Node(i)) => i,
                Some(Hit::Center) => st.chart_root,
                None => return false,
            };
            tip.set_text(Some(&node_tooltip(tree, idx)));
            true
        });
    }

    let motion = gtk::EventControllerMotion::new();
    {
        let (state, ui2) = (Rc::clone(state), Rc::clone(ui));
        motion.connect_motion(move |_, x, y| {
            let hit = chart_hit(&state, &ui2, x, y);
            let mut ch = ui2.chart.borrow_mut();
            if ch.hover != hit {
                ch.hover = hit;
                ui2.chart_area.queue_draw();
            }
        });
        let ui3 = Rc::clone(ui);
        motion.connect_leave(move |_| {
            ui3.chart.borrow_mut().hover = None;
            ui3.chart_area.queue_draw();
        });
    }
    area.add_controller(motion);

    let left = gtk::GestureClick::builder().button(1).build();
    {
        let (state, ui2) = (Rc::clone(state), Rc::clone(ui));
        left.connect_released(move |_, _, x, y| match chart_hit(&state, &ui2, x, y) {
            Some(Hit::Node(i)) => select_node(&state, &ui2, i, true),
            Some(Hit::Center) => {
                let up = {
                    let st = state.borrow();
                    st.tree.as_ref().map(|t| t.node(st.chart_root).parent)
                };
                if let Some(p) = up.filter(|&p| p != NONE) {
                    select_node(&state, &ui2, p, true);
                }
            }
            None => {}
        });
    }
    area.add_controller(left);

    let right = gtk::GestureClick::builder().button(3).build();
    {
        let (state, ui2) = (Rc::clone(state), Rc::clone(ui));
        right.connect_pressed(move |_, _, x, y| {
            if let Some(Hit::Node(i)) = chart_hit(&state, &ui2, x, y) {
                select_node(&state, &ui2, i, true);
                show_context_menu(&ui2, &ui2.chart_area, x, y);
            }
        });
    }
    area.add_controller(right);
}

fn update_chart_ui(state: &State, ui: &Ui) {
    let st = state.borrow();
    if let Some(t) = &st.tree {
        let rings = ui.chart.borrow().kind == ChartKind::Rings;
        ui.chart_label.set_visible(rings);
        ui.chart_label.set_text(&format!("{}\n{}", t.name(st.chart_root), fmt_size(t.node(st.chart_root).size)));
    }
    ui.chart_area.queue_draw();
}

/// Single entry point for "this node is now the selected one".
fn select_node(state: &State, ui: &Rc<Ui>, idx: u32, reveal: bool) {
    {
        let mut st = state.borrow_mut();
        let Some(tree) = &st.tree else { return };
        let n = tree.node(idx);
        let root = if n.is_dir { idx } else if n.parent != NONE { n.parent } else { idx };
        st.selected = idx;
        st.chart_root = root;
    }
    if reveal {
        treeview::reveal(state, ui, idx);
    }
    ui.item_actions[0].set_enabled(true);
    ui.item_actions[1].set_enabled(true);
    ui.item_actions[2].set_enabled(idx != 0);
    update_chart_ui(state, ui);
}

fn show_context_menu(ui: &Ui, parent: &impl IsA<gtk::Widget>, x: f64, y: f64) {
    let pop = gtk::PopoverMenu::from_model(Some(&ui.context_menu));
    pop.set_parent(parent);
    pop.set_has_arrow(false);
    pop.set_halign(gtk::Align::Start);
    pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop.popup();
}

// ───────────────────────────── signals & actions ─────────────────────────────

fn wire_misc(state: &State, ui: &Rc<Ui>, cancel_btn: &gtk::Button) {
    {
        let state = Rc::clone(state);
        ui.banner.connect_button_clicked(move |b| {
            b.set_revealed(false);
            state.borrow_mut().banner_dismissed = true;
        });
    }
    {
        let (state, ui2) = (Rc::clone(state), Rc::clone(ui));
        cancel_btn.connect_clicked(move |_| {
            let has_tree = {
                let mut st = state.borrow_mut();
                if let Some(flag) = st.cancel_flag.take() {
                    flag.store(true, Ordering::Relaxed);
                }
                st.scan_id += 1;
                if let Some(root) = st.tree.as_ref().map(|t| t.root_path.clone()) {
                    st.root_path = root;
                }
                st.tree.is_some()
            };
            if has_tree {
                show_page(&ui2, "results");
                update_banner(&state, &ui2);
            } else {
                go_home(&state, &ui2);
            }
        });
    }
    // Drop a folder onto the window to scan it.
    let (state, ui2) = (Rc::clone(state), Rc::clone(ui));
    let drop = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    drop.connect_drop(move |_, value, _, _| match value.get::<gio::File>().ok().and_then(|f| f.path()) {
        Some(path) => {
            start_scan(&state, &ui2, path);
            true
        }
        None => false,
    });
    ui.window.add_controller(drop);
}

fn add_action(ui: &Ui, name: &str, f: impl Fn() + 'static) {
    let a = gio::SimpleAction::new(name, None);
    a.connect_activate(move |_, _| f());
    ui.window.add_action(&a);
}

fn selected_path(state: &State) -> Option<(PathBuf, bool)> {
    let st = state.borrow();
    let t = st.tree.as_ref()?;
    (st.selected != NONE).then(|| (t.node_path(st.selected), t.node(st.selected).is_dir))
}

fn install_actions(app: &adw::Application, state: &State, ui: &Rc<Ui>) {
    {
        let (s, u) = (Rc::clone(state), Rc::clone(ui));
        add_action(ui, "open-folder", move || open_folder_dialog(&s, &u));
    }
    {
        let (s, u) = (Rc::clone(state), Rc::clone(ui));
        add_action(ui, "rescan", move || {
            let p = s.borrow().root_path.clone();
            start_scan(&s, &u, p);
        });
    }
    {
        let (s, u) = (Rc::clone(state), Rc::clone(ui));
        add_action(ui, "home", move || go_home(&s, &u));
    }
    {
        let u = Rc::clone(ui);
        add_action(ui, "about", move || {
            adw::AboutDialog::builder()
                .application_name("Disk Space Analyzer")
                .application_icon(APP_ID)
                .developer_name("kalpurush")
                .version(env!("CARGO_PKG_VERSION"))
                .comments("See what is using your disk space.")
                .build()
                .present(Some(&u.window));
        });
    }

    for a in &ui.item_actions {
        ui.window.add_action(a);
    }
    {
        let (s, u) = (Rc::clone(state), Rc::clone(ui));
        ui.item_actions[0].connect_activate(move |_, _| {
            if let Some((path, is_dir)) = selected_path(&s) {
                let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
                if is_dir {
                    launcher.launch(Some(&u.window), gio::Cancellable::NONE, |_| {});
                } else {
                    launcher.open_containing_folder(Some(&u.window), gio::Cancellable::NONE, |_| {});
                }
            }
        });
    }
    {
        let (s, u) = (Rc::clone(state), Rc::clone(ui));
        ui.item_actions[1].connect_activate(move |_, _| {
            if let Some((path, _)) = selected_path(&s) {
                u.window.clipboard().set_text(&path.to_string_lossy());
                u.toasts.add_toast(toast("Path copied to clipboard".into(), 2));
            }
        });
    }
    {
        let (s, u) = (Rc::clone(state), Rc::clone(ui));
        ui.item_actions[2].connect_activate(move |_, _| {
            let sel = s.borrow().selected;
            if sel != NONE && sel != 0 {
                confirm_and_trash(&s, &u, sel);
            }
        });
    }

    // Rings / Treemap
    {
        let u = Rc::clone(ui);
        let a = gio::SimpleAction::new_stateful("chart", Some(glib::VariantTy::STRING), &"rings".to_variant());
        a.connect_activate(move |a, p| {
            let Some(v) = p.and_then(|p| p.get::<String>()) else { return };
            a.set_state(&v.to_variant());
            {
                let mut ch = u.chart.borrow_mut();
                ch.kind = if v == "treemap" { ChartKind::Treemap } else { ChartKind::Rings };
                ch.hover = None;
            }
            u.chart_area.queue_draw();
            u.chart_label.set_visible(v == "rings");
        });
        ui.window.add_action(&a);
    }

    let font_pct = Rc::new(RefCell::new(100u32));
    {
        let f = Rc::clone(&font_pct);
        add_action(ui, "text-larger", move || {
            let mut p = f.borrow_mut();
            *p = (*p + 10).min(160);
            set_font_scale(*p);
        });
    }
    {
        let f = Rc::clone(&font_pct);
        add_action(ui, "text-smaller", move || {
            let mut p = f.borrow_mut();
            *p = p.saturating_sub(10).max(80);
            set_font_scale(*p);
        });
    }
    {
        let f = Rc::clone(&font_pct);
        add_action(ui, "text-reset", move || {
            *f.borrow_mut() = 100;
            set_font_scale(100);
        });
    }

    let quit = gio::SimpleAction::new("quit", None);
    {
        let app = app.clone();
        quit.connect_activate(move |_, _| app.quit());
    }
    app.add_action(&quit);

    app.set_accels_for_action("win.open-folder", &["<Control>o"]);
    app.set_accels_for_action("win.rescan", &["F5", "<Control>r"]);
    app.set_accels_for_action("win.home", &["<Alt>Home"]);
    app.set_accels_for_action("win.trash-selected", &["Delete"]);
    app.set_accels_for_action("win.copy-path", &["<Control><Shift>c"]);
    app.set_accels_for_action("win.text-larger", &["<Control>equal", "<Control>plus"]);
    app.set_accels_for_action("win.text-smaller", &["<Control>minus"]);
    app.set_accels_for_action("win.text-reset", &["<Control>0"]);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
}

fn open_folder_dialog(state: &State, ui: &Rc<Ui>) {
    let dialog = gtk::FileDialog::builder().title("Choose Folder to Analyze").modal(true).build();
    dialog.set_initial_folder(Some(&gio::File::for_path(&state.borrow().root_path)));
    let (state, ui2) = (Rc::clone(state), Rc::clone(ui));
    dialog.select_folder(Some(&ui.window), gio::Cancellable::NONE, move |res| {
        if let Some(path) = res.ok().and_then(|f| f.path()) {
            start_scan(&state, &ui2, path);
        }
    });
}

// ───────────────────────────── pages & scanning ─────────────────────────────

fn show_page(ui: &Ui, name: &str) {
    ui.stack.set_visible_child_name(name);
    ui.home_btn.set_visible(name != "home");
    ui.rescan_btn.set_visible(name == "results");
    if name != "results" {
        ui.banner.set_revealed(false);
    }
}

fn go_home(state: &State, ui: &Rc<Ui>) {
    if let Some(flag) = state.borrow_mut().cancel_flag.take() {
        flag.store(true, Ordering::Relaxed);
    }
    state.borrow_mut().scan_id += 1;
    ui.title.set_title("Disk Space Analyzer");
    ui.title.set_subtitle("");
    show_page(ui, "home");
    home::refresh(state, ui);
}

fn show_error(ui: &Ui, title: &str, desc: &str) {
    ui.error_page.set_title(title);
    ui.error_page.set_description(Some(&glib::markup_escape_text(desc)));
    ui.title.set_title("Disk Space Analyzer");
    ui.title.set_subtitle("");
    show_page(ui, "error");
}

fn update_banner(state: &State, ui: &Ui) {
    let st = state.borrow();
    let mut parts: Vec<String> = Vec::new();
    if !st.banner_dismissed {
        if let Some(n) = st.volume.as_ref().and_then(|v| sharing_note(&v.fs_type)) {
            parts.push(n);
        }
    }
    if let Some(t) = &st.tree {
        if t.skipped_errors > 0 {
            parts.push(format!("{} items could not be read.", fmt_count(t.skipped_errors)));
        }
    }
    if parts.is_empty() || st.banner_dismissed {
        ui.banner.set_revealed(false);
    } else {
        ui.banner.set_title(&parts.join(" "));
        ui.banner.set_revealed(true);
    }
}

fn start_scan(state: &State, ui: &Rc<Ui>, path: PathBuf) {
    let (scan_id, cancel) = {
        let mut st = state.borrow_mut();
        if let Some(prev) = st.cancel_flag.take() {
            prev.store(true, Ordering::Relaxed);
        }
        st.scan_id += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        st.root_path = path.clone();
        st.volume = None;
        st.cancel_flag = Some(Arc::clone(&cancel));
        (st.scan_id, cancel)
    };

    ui.title.set_title("Scanning…");
    ui.title.set_subtitle(&path.display().to_string());
    ui.scan_page.set_description(Some(&glib::markup_escape_text(&path.display().to_string())));
    show_page(ui, "scanning");

    let (tx, rx) = async_channel::unbounded::<ScanMsg>();
    let scan_path = path.clone();
    std::thread::spawn(move || {
        let _ = tx.send_blocking(ScanMsg::Volume(query_volume(&scan_path)));
        if let Some(tree) = scan_directory(&scan_path, true, &cancel, &tx) {
            let _ = tx.send_blocking(ScanMsg::Finished(Ok(tree)));
        }
    });

    let (state, ui) = (Rc::clone(state), Rc::clone(ui));
    glib::spawn_future_local(async move {
        while let Ok(msg) = rx.recv().await {
            if state.borrow().scan_id != scan_id {
                break;
            }
            match msg {
                ScanMsg::Volume(v) => state.borrow_mut().volume = v,
                ScanMsg::Progress { files, bytes } => ui.scan_page.set_description(Some(&format!(
                    "{} items · {}",
                    fmt_count(files),
                    fmt_size(bytes)
                ))),
                ScanMsg::Finished(Ok(tree)) => {
                    {
                        let mut st = state.borrow_mut();
                        st.root_path = tree.root_path.clone();
                        st.tree = Some(tree);
                        st.selected = 0;
                        st.chart_root = 0;
                        st.cancel_flag = None;
                    }
                    ui.chart.borrow_mut().invalidate();
                    treeview::rebuild(&state, &ui);
                    select_node(&state, &ui, 0, false);
                    let sub = {
                        let st = state.borrow();
                        let mut parts = vec![st.root_path.display().to_string()];
                        if let Some(v) = &st.volume {
                            parts.push(format!("{} free of {}", fmt_size(v.free), fmt_size(v.total)));
                        }
                        if let Some(t) = &st.tree {
                            if t.hardlinks_deduped > 0 {
                                parts.push(format!("{} hardlinks excluded", fmt_count(t.hardlinks_deduped)));
                            }
                        }
                        parts.join(" · ")
                    };
                    ui.title.set_title("Disk Space Analyzer");
                    ui.title.set_subtitle(&sub);
                    show_page(&ui, "results");
                    update_banner(&state, &ui);
                }
                ScanMsg::Finished(Err(err)) => {
                    state.borrow_mut().cancel_flag = None;
                    show_error(&ui, "Unable to Scan Folder", &err);
                }
            }
        }
    });
}

// ───────────────────────────── trash & undo ─────────────────────────────

fn toast(msg: String, secs: u32) -> adw::Toast {
    adw::Toast::builder().title(msg).timeout(secs).use_markup(false).build()
}

fn after_tree_change(state: &State, ui: &Rc<Ui>, focus: u32) {
    ui.chart.borrow_mut().invalidate();
    treeview::rebuild(state, ui);
    select_node(state, ui, focus, true);
}

fn confirm_and_trash(state: &State, ui: &Rc<Ui>, idx: u32) {
    let (name, size, is_dir, path, scan_id) = {
        let st = state.borrow();
        let Some(tree) = &st.tree else { return };
        let n = tree.node(idx);
        (tree.name(idx).to_string(), n.size, n.is_dir, tree.node_path(idx), st.scan_id)
    };
    let dialog = adw::AlertDialog::builder()
        .heading(format!("Move “{}” to Trash?", name))
        .body(format!(
            "The {} ({}) will be moved to the Trash. You can restore it from there.",
            if is_dir { "folder" } else { "file" },
            fmt_size(size)
        ))
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", "Cancel"), ("trash", "Move to Trash")]);
    dialog.set_response_appearance("trash", adw::ResponseAppearance::Destructive);

    let (state, ui2) = (Rc::clone(state), Rc::clone(ui));
    dialog.choose(Some(&ui.window), gio::Cancellable::NONE, move |response| {
        if response != "trash" {
            return;
        }
        if let Err(err) = trash::delete(&path) {
            ui2.toasts.add_toast(toast(format!("Couldn’t trash “{}”: {}", name, err), 6));
            return;
        }
        let (detached, parent) = {
            let mut st = state.borrow_mut();
            if st.scan_id != scan_id {
                return;
            }
            let Some(t) = st.tree.as_mut() else { return };
            let parent = t.node(idx).parent;
            (t.detach(idx), parent)
        };
        after_tree_change(&state, &ui2, if parent == NONE { 0 } else { parent });

        let t = adw::Toast::builder()
            .title(format!("Moved “{}” to Trash", name))
            .button_label("Undo")
            .timeout(7)
            .use_markup(false)
            .build();
        let (state, ui3) = (Rc::clone(&state), Rc::clone(&ui2));
        t.connect_button_clicked(move |_| undo_trash(&state, &ui3, &path, &name, detached, scan_id));
        ui2.toasts.add_toast(t);
    });
}

fn undo_trash(state: &State, ui: &Rc<Ui>, path: &Path, name: &str, detached: Option<Detached>, scan_id: u64) {
    let item = trash::os_limited::list()
        .ok()
        .and_then(|items| items.into_iter().rev().find(|it| it.original_path() == path));
    let msg = match item {
        None => format!("“{}” is no longer in the Trash", name),
        Some(item) => match trash::os_limited::restore_all(std::iter::once(item)) {
            Ok(()) => {
                if let Some(d) = detached {
                    let ok = {
                        let mut st = state.borrow_mut();
                        let current = st.scan_id == scan_id;
                        match st.tree.as_mut() {
                            Some(t) if current => {
                                t.reattach(d);
                                true
                            }
                            _ => false,
                        }
                    };
                    if ok {
                        after_tree_change(state, ui, d.idx);
                    }
                }
                format!("Restored “{}”", name)
            }
            Err(err) => format!("Couldn’t restore “{}”: {}", name, err),
        },
    };
    ui.toasts.add_toast(toast(msg, 4));
}
