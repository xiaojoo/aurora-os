//! Native Aurora desktop shell and Slint event-loop wiring.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod browser;
mod calc;
mod desktop;
mod dock;
mod editor;
mod files;
mod lunar;
mod mail;
mod maps;
mod model;
mod monitor;
mod photos;
mod store;

use chrono::Datelike;
use std::cell::RefCell;
use std::rc::Rc;

slint::include_modules!();

/// 改浏览器状态,再把结果推给界面。
fn run_browser(
    weak: &slint::Weak<MainWindow>,
    state: &Rc<RefCell<browser::Browser>>,
    action: impl FnOnce(&mut browser::Browser),
) {
    let Some(ui) = weak.upgrade() else {
        return;
    };
    action(&mut state.borrow_mut());
    sync_browser(&ui, &state.borrow());
}

fn sync_browser(ui: &MainWindow, browser: &browser::Browser) {
    let active = browser.active_index();
    let tabs: Vec<BrowserTab> = browser
        .tabs()
        .iter()
        .enumerate()
        .map(|(index, tab)| BrowserTab {
            title: tab.title().into(),
            active: index == active,
        })
        .collect();
    let tab = browser.active_tab();
    ui.set_browser_tabs(slint::ModelRc::new(slint::VecModel::from(tabs)));
    ui.set_browser_url(tab.url().into());
    ui.set_browser_page_kind(browser::page_kind(tab.url()));
    ui.set_browser_page_title(tab.title().into());
    ui.set_browser_page_body(browser::page_body(tab.url()).into());
    ui.set_browser_can_back(tab.can_back());
    ui.set_browser_can_forward(tab.can_forward());
    ui.set_browser_blocked(browser.blocked() as i32);
}

/// 改编辑器状态,再把结果推给界面。
fn run_editor(
    weak: &slint::Weak<MainWindow>,
    state: &Rc<RefCell<editor::Editor>>,
    action: impl FnOnce(&mut editor::Editor),
) {
    let Some(ui) = weak.upgrade() else {
        return;
    };
    action(&mut state.borrow_mut());
    sync_editor(&ui, &state.borrow());
}

/// 改监视器状态,再把结果推给界面。
fn run_monitor(
    weak: &slint::Weak<MainWindow>,
    state: &Rc<RefCell<monitor::Monitor>>,
    action: impl FnOnce(&mut monitor::Monitor),
) {
    let Some(ui) = weak.upgrade() else {
        return;
    };
    action(&mut state.borrow_mut());
    sync_monitor(&ui, &state.borrow());
}

fn sync_editor(ui: &MainWindow, editor: &editor::Editor) {
    let active = editor.active_index();
    let tabs: Vec<EditorTab> = editor
        .docs()
        .iter()
        .enumerate()
        .map(|(index, doc)| EditorTab {
            name: doc.name.clone().into(),
            dirty: doc.dirty(),
            active: index == active,
        })
        .collect();
    let doc = editor.active_doc();
    ui.set_editor_tabs(slint::ModelRc::new(slint::VecModel::from(tabs)));
    // 内容相同就不重复写入,避免界面侧把光标重置
    if ui.get_editor_content() != doc.text.as_str() {
        ui.set_editor_content(doc.text.as_str().into());
    }
    ui.set_editor_line_count(doc.line_count() as i32);
    // 行号整段文本:与正文同字体同字号渲染,行距由同一套排版决定,不会随行数累积错位
    let numbers = (1..=doc.line_count()).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
    ui.set_editor_line_numbers(numbers.into());
    ui.set_editor_char_count(doc.char_count() as i32);
    ui.set_editor_language(editor.language().into());
    ui.set_editor_dirty(doc.dirty());
    // 窗口标题:文档名;有未保存修改时加"— 已编辑",和 macOS 文本编辑一致
    ui.set_editor_title(
        if doc.dirty() {
            format!("{} — 已编辑", doc.name)
        } else {
            doc.name.clone()
        }
        .into(),
    );
    ui.set_editor_save_status(
        if doc.dirty() {
            "未保存"
        } else if doc.save_count > 0 {
            "已保存"
        } else {
            "无更改"
        }
        .into(),
    );
    ui.set_editor_match_count(editor.match_count() as i32);
    ui.set_editor_current_match(editor.current_match() as i32);
    ui.set_editor_can_undo(editor.can_undo());
    ui.set_editor_can_redo(editor.can_redo());
    ui.set_editor_cursor_line(editor.cursor_line() as i32);
    ui.set_editor_cursor_column(editor.cursor_column() as i32);
    let highlighted = editor.highlighted_markdown();
    let styled = slint::StyledText::from_markdown(&highlighted)
        .unwrap_or_else(|_| slint::StyledText::from_plain_text(doc.text.as_str()));
    ui.set_editor_highlighted(styled);
}

fn sync_monitor(ui: &MainWindow, monitor: &monitor::Monitor) {
    let rows: Vec<ProcRowData> = monitor
        .sorted()
        .into_iter()
        .map(|p| ProcRowData {
            pid: p.pid,
            name: p.name.into(),
            cpu: format!("{:.1}%", p.cpu).into(),
            mem: format!("{} MB", p.mem_mb).into(),
            hot: p.cpu > 20.0,
            selected: monitor.selected() == Some(p.pid),
        })
        .collect();
    ui.set_monitor_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
    ui.set_monitor_cpu_history(slint::ModelRc::new(slint::VecModel::from(
        monitor.cpu_history().to_vec(),
    )));
    ui.set_monitor_mem_history(slint::ModelRc::new(slint::VecModel::from(
        monitor.mem_history().to_vec(),
    )));
    ui.set_monitor_cpu_text(format!("{:.0}%", monitor.cpu_now() * 100.0).into());
    ui.set_monitor_mem_text(format!("{:.1} / 16 GB", monitor.mem_now() * 16.0).into());
    ui.set_monitor_cpu_ratio(monitor.cpu_now());
    ui.set_monitor_mem_ratio(monitor.mem_now());
    ui.set_monitor_sort_key(monitor.sort_key().code());
    ui.set_monitor_sort_asc(monitor.ascending());
    ui.set_monitor_can_end(monitor.can_end_selected());
    ui.set_monitor_summary(
        format!(
            "{} 个进程 · 总 CPU {:.1}%",
            monitor.process_count(),
            monitor.total_cpu()
        )
        .into(),
    );
}

fn sync_photos(ui: &MainWindow, photos: &photos::Photos) {
    ui.set_photo_preview_image(photos.image());
    ui.set_photo_index(photos.index() as i32);
    ui.set_photo_zoom(photos.zoom());
    ui.set_photo_rotation(photos.rotation() as i32);
}

fn run_photos(
    weak: &slint::Weak<MainWindow>,
    state: &Rc<RefCell<photos::Photos>>,
    action: impl FnOnce(&mut photos::Photos),
) {
    let Some(ui) = weak.upgrade() else {
        return;
    };
    action(&mut state.borrow_mut());
    sync_photos(&ui, &state.borrow());
}

/// 改邮箱状态,再把结果推给界面。
fn run_mail(
    weak: &slint::Weak<MainWindow>,
    state: &Rc<RefCell<mail::Mailbox>>,
    action: impl FnOnce(&mut mail::Mailbox),
) {
    let Some(ui) = weak.upgrade() else {
        return;
    };
    action(&mut state.borrow_mut());
    sync_mail(&ui, &state.borrow());
}

/// 改地图状态,再把结果推给界面。
fn run_maps(
    weak: &slint::Weak<MainWindow>,
    state: &Rc<RefCell<maps::Maps>>,
    action: impl FnOnce(&mut maps::Maps),
) {
    let Some(ui) = weak.upgrade() else {
        return;
    };
    action(&mut state.borrow_mut());
    sync_maps(&ui, &state.borrow());
}

/// 改软件中心状态,再把结果推给界面。
fn run_store(
    weak: &slint::Weak<MainWindow>,
    state: &Rc<RefCell<store::Store>>,
    action: impl FnOnce(&mut store::Store),
) {
    let Some(ui) = weak.upgrade() else {
        return;
    };
    action(&mut state.borrow_mut());
    sync_store(&ui, &state.borrow());
}

/// 把桌面图标的 6 个位置按 [x0,y0,x1,y1,...] 推给界面。
fn sync_dock(ui: &MainWindow, dock: &dock::DockAnimation) {
    ui.set_dock_scales(slint::ModelRc::new(slint::VecModel::from(
        dock.scales().to_vec(),
    )));
    ui.set_dock_offsets(slint::ModelRc::new(slint::VecModel::from(
        dock.offsets().to_vec(),
    )));
}

fn sync_desktop(ui: &MainWindow, desktop: &desktop::Desktop) {
    let mut flat: Vec<f32> = Vec::with_capacity(desktop::COUNT * 2);
    for i in 0..desktop::COUNT {
        let (x, y) = desktop.position(i);
        flat.push(x);
        flat.push(y);
    }
    ui.set_desktop_layout(slint::ModelRc::new(slint::VecModel::from(flat)));
    // 当前图标缩放一并下发:界面里图标、选中框、拖动范围、框选范围都按它换算
    ui.set_desktop_scale(desktop.icon_size().scale());
}

fn sync_calc(ui: &MainWindow, calc: &calc::Calculator) {
    ui.set_calc_display(calc.display().into());
    ui.set_calc_history(calc.history().into());
    ui.set_calc_error(calc.is_error());
    ui.set_calc_active_op(calc.active_op_code());
    ui.set_calc_all_clear(calc.shows_all_clear());
}

fn mail_item(m: &mail::Mail, active: bool) -> MailItem {
    MailItem {
        id: m.id,
        who: m.who.as_str().into(),
        initial: m.initial().into(),
        subject: m.subject.as_str().into(),
        body: m.body.as_str().into(),
        time: m.time.as_str().into(),
        unread: m.unread,
        active,
    }
}

fn sync_mail(ui: &MainWindow, mailbox: &mail::Mailbox) {
    let selected_id = mailbox.selected_id();
    let rows: Vec<MailItem> = mailbox
        .list()
        .into_iter()
        .map(|m| mail_item(m, Some(m.id) == selected_id))
        .collect();
    ui.set_mail_list(slint::ModelRc::new(slint::VecModel::from(rows)));
    ui.set_mail_folder(mailbox.folder().code());
    ui.set_mail_folder_name(mailbox.folder().name().into());
    ui.set_mail_folder_count(mailbox.count_in(mailbox.folder()) as i32);
    ui.set_mail_unread_count(mailbox.unread_count() as i32);
    ui.set_mail_notice(mailbox.notice().into());
    match mailbox.selected_mail() {
        Some(m) => {
            ui.set_mail_selected(mail_item(m, true));
            ui.set_mail_has_selection(true);
        }
        None => ui.set_mail_has_selection(false),
    }
}

fn sync_maps(ui: &MainWindow, maps: &maps::Maps) {
    let visible = maps.visible();
    let selected = maps.selected();
    let items: Vec<PlaceItem> = maps::Maps::places()
        .iter()
        .enumerate()
        .map(|(index, p)| PlaceItem {
            index: index as i32,
            name: p.name.into(),
            detail: p.detail.into(),
            km: p.km,
            minutes: p.minutes,
            wx: p.wx,
            wy: p.wy,
            visible: visible.contains(&index),
            active: selected == Some(index),
        })
        .collect();
    ui.set_maps_list(slint::ModelRc::new(slint::VecModel::from(items)));
    ui.set_maps_match_count(visible.len() as i32);
    match maps.selected_place() {
        Some(p) => {
            ui.set_maps_has_selection(true);
            ui.set_maps_selected_name(p.name.into());
            ui.set_maps_selected_minutes(p.minutes);
            ui.set_maps_selected_km(p.km);
            ui.set_maps_selected_wx(p.wx);
            ui.set_maps_selected_wy(p.wy);
        }
        None => ui.set_maps_has_selection(false),
    }
    ui.set_maps_zoom(maps.zoom());
    let (cx, cy) = maps.center();
    ui.set_maps_center_x(cx);
    ui.set_maps_center_y(cy);
}

fn sync_store(ui: &MainWindow, store: &store::Store) {
    let rows: Vec<AppItem> = store
        .visible()
        .into_iter()
        .map(|(index, a)| AppItem {
            index: index as i32,
            name: a.name.into(),
            detail: a.detail.into(),
            icon: a.icon.into(),
            state: a.state.code(),
            progress: a.progress,
            system: a.system,
        })
        .collect();
    ui.set_store_list(slint::ModelRc::new(slint::VecModel::from(rows)));
    ui.set_store_section(match store.section() {
        store::Section::Featured => 0,
        store::Section::All => 1,
        store::Section::Installed => 2,
        store::Section::Updates => 3,
    });
    ui.set_store_section_title(store.section().title().into());
    ui.set_store_category(store.category());
    ui.set_store_update_count(store.update_count() as i32);
    // 横幅只在"推荐"且无筛选时出现
    ui.set_store_show_banner(store.section() == store::Section::Featured && store.category() == 0);
}

/// 把终端文本按行分类后推给界面。
fn push_terminal(ui: &MainWindow, text: &str) {
    let lines: Vec<TerminalLine> = text
        .split('\n')
        .map(|line| TerminalLine {
            text: line.into(),
            kind: model::classify_line(line),
        })
        .collect();
    ui.set_terminal_output(text.into());
    ui.set_terminal_lines(slint::ModelRc::new(slint::VecModel::from(lines)));
}

fn sync_files(ui: &MainWindow, model: &files::FileModel) {
    let entries: Vec<FileEntry> = model
        .entries()
        .into_iter()
        .map(|entry| FileEntry {
            name: entry.name.into(),
            kind: entry.kind,
            size: entry.size.into(),
            date: entry.date.into(),
            perm: entry.perm.into(),
        })
        .collect();
    let count = entries.len() as i32;
    ui.set_file_entries(slint::ModelRc::new(slint::VecModel::from(entries)));
    ui.set_file_selection(slint::ModelRc::new(slint::VecModel::from(
        model.selection(),
    )));
    ui.set_file_path(model.current().into());
    ui.set_file_can_back(model.can_back());
    ui.set_file_can_forward(model.can_forward());
    ui.set_file_can_up(model.parent().is_some());
    ui.set_file_sort_key(model.sort_key());
    ui.set_file_sort_ascending(model.sort_ascending());
    ui.set_file_count(count);
    ui.set_file_selected_count(model.selected_count() as i32);
    ui.set_file_selected_name(model.selected_name().unwrap_or_default().into());
    ui.set_file_can_paste(model.can_paste());
    ui.set_file_cut_state(model.clipboard_is_cut());
    let trash_count = model.trash_count() as i32;
    let trash: Vec<TrashEntry> = model
        .trash_entries()
        .into_iter()
        .map(|item| TrashEntry {
            id: item.id,
            name: item.entry.name.into(),
            kind: item.entry.kind,
            size: item.entry.size.into(),
            date: item.entry.date.into(),
            origin: item.origin.into(),
        })
        .collect();
    ui.set_trash_count(trash_count);
    ui.set_trash_entries(slint::ModelRc::new(slint::VecModel::from(trash)));
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    let file_model = Rc::new(RefCell::new(files::FileModel::new()));
    sync_files(&ui, &file_model.borrow());
    push_terminal(&ui, model::INITIAL_TERMINAL);
    let ui_handle = ui.as_weak();
    let clock_handle = ui.as_weak();
    let update_clock = move || {
        let Some(ui) = clock_handle.upgrade() else {
            return;
        };
        let now = chrono::Local::now();
        let (time, date, widget_date) = model::clock_parts(&now);
        ui.set_current_time(time.into());
        ui.set_current_date(date.into());
        ui.set_widget_date(widget_date.into());
        ui.set_today_year(now.year());
        ui.set_today_month(now.month() as i32);
        ui.set_today_day(now.day() as i32);
    };
    update_clock();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_secs(60),
        update_clock,
    );

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_navigate(move |path| {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        let ok = files_handle.borrow_mut().navigate(path.as_str());
        ui.set_file_error(if ok {
            "".into()
        } else {
            "找不到路径".into()
        });
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_back(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        if files_handle.borrow_mut().back() {
            ui.set_file_error("".into());
            sync_files(&ui, &files_handle.borrow());
        }
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_forward(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        if files_handle.borrow_mut().forward() {
            ui.set_file_error("".into());
            sync_files(&ui, &files_handle.borrow());
        }
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_up(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        let parent = files_handle.borrow().parent();
        if let Some(parent) = parent {
            files_handle.borrow_mut().navigate(&parent);
            ui.set_file_error("".into());
            sync_files(&ui, &files_handle.borrow());
        }
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_select(move |index, ctrl, shift| {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle
            .borrow_mut()
            .select(index as usize, ctrl, shift);
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_activate(move |index| {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        let target = files_handle.borrow_mut().activate(index as usize);
        sync_files(&ui, &files_handle.borrow());
        match target {
            Some(files::OpenTarget::Editor) => ui.invoke_open_file_app(0),
            Some(files::OpenTarget::Photos) => ui.invoke_open_file_app(1),
            Some(files::OpenTarget::Browser) => ui.invoke_open_file_app(2),
            Some(files::OpenTarget::Music) => ui.invoke_open_file_app(3),
            Some(files::OpenTarget::Directory(_)) | None => {}
        }
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_sort(move |key| {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().sort(key);
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_new_folder(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().new_folder();
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_new_text(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().new_text();
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_delete(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().delete_selected();
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_rename(move |name| {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        let ok = files_handle.borrow_mut().rename_selected(name.as_str());
        ui.set_file_error(if ok {
            "".into()
        } else {
            "名称无效或已存在".into()
        });
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_copy(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().copy_selected(false);
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_cut(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().copy_selected(true);
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_file_paste(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().paste();
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_trash_restore(move |id| {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().restore_trash(id);
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_trash_purge(move |id| {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().purge_trash(id);
        sync_files(&ui, &files_handle.borrow());
    });

    let files_handle = Rc::clone(&file_model);
    let ui_files = ui.as_weak();
    ui.on_trash_empty(move || {
        let Some(ui) = ui_files.upgrade() else {
            return;
        };
        files_handle.borrow_mut().empty_trash();
        sync_files(&ui, &files_handle.borrow());
    });

    ui.on_search_match(|text, query| model::search_matches(text.as_str(), query.as_str()));
    // 日历的农历文字
    ui.on_lunar_label(|y, m, d| lunar::label(y, m, d).into());
    ui.on_lunar_detail(|y, m, d| lunar::detail(y, m, d).into());

    let browser_state = Rc::new(RefCell::new(browser::Browser::new()));
    sync_browser(&ui, &browser_state.borrow());
    // 每个浏览器回调都是"改状态 → 推给界面";用 run_browser 收口,避免八份重复样板。
    {
        let state = Rc::clone(&browser_state);
        let weak = ui.as_weak();
        ui.on_browser_navigate(move |url| run_browser(&weak, &state, |b| b.go(url.as_str())));
    }
    {
        let state = Rc::clone(&browser_state);
        let weak = ui.as_weak();
        ui.on_browser_back(move || {
            run_browser(&weak, &state, |b| {
                let _ = b.back();
            });
        });
    }
    {
        let state = Rc::clone(&browser_state);
        let weak = ui.as_weak();
        ui.on_browser_forward(move || {
            run_browser(&weak, &state, |b| {
                let _ = b.forward();
            });
        });
    }
    {
        let state = Rc::clone(&browser_state);
        let weak = ui.as_weak();
        ui.on_browser_reload(move || run_browser(&weak, &state, |b| b.reload()));
    }
    {
        let state = Rc::clone(&browser_state);
        let weak = ui.as_weak();
        ui.on_browser_home(move || run_browser(&weak, &state, |b| b.home()));
    }
    {
        let state = Rc::clone(&browser_state);
        let weak = ui.as_weak();
        ui.on_browser_new_tab(move || run_browser(&weak, &state, |b| b.new_tab()));
    }
    {
        let state = Rc::clone(&browser_state);
        let weak = ui.as_weak();
        ui.on_browser_select_tab(move |index| {
            run_browser(&weak, &state, |b| b.select_tab(index.max(0) as usize));
        });
    }
    {
        let state = Rc::clone(&browser_state);
        let weak = ui.as_weak();
        ui.on_browser_close_tab(move |index| {
            run_browser(&weak, &state, |b| b.close_tab(index.max(0) as usize));
        });
    }

    // ---- Dock:距离衰减 + 弹簧 + 邻居推开 ----
    let dock_state = Rc::new(RefCell::new(dock::DockAnimation::new()));
    sync_dock(&ui, &dock_state.borrow());
    {
        let state = Rc::clone(&dock_state);
        let weak = ui.as_weak();
        ui.on_dock_hover(move |x| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            state.borrow_mut().set_pointer(x);
            sync_dock(&ui, &state.borrow());
            ui.set_dock_animating(true);
        });
    }
    {
        let state = Rc::clone(&dock_state);
        let weak = ui.as_weak();
        ui.on_dock_leave(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            state.borrow_mut().leave();
            sync_dock(&ui, &state.borrow());
            ui.set_dock_animating(true);
        });
    }
    {
        let state = Rc::clone(&dock_state);
        let weak = ui.as_weak();
        ui.on_dock_tick(move || {
            let Some(ui) = weak.upgrade() else {
                return false;
            };
            let moving = state.borrow_mut().tick(1.0 / 120.0);
            sync_dock(&ui, &state.borrow());
            moving
        });
    }
    {
        let state = Rc::clone(&dock_state);
        ui.on_dock_set_reduced(move |reduced| {
            state.borrow_mut().set_reduced(reduced);
        });
    }

    // ---- 桌面图标:吸附与避让重叠 ----
    // 初始工作区按 1280×800 的默认窗口估算(800 - 88 - 36 = 676 高);界面一出来会立刻用真实尺寸校正。
    let desktop_state = Rc::new(RefCell::new(desktop::Desktop::new(1280.0, 676.0)));
    sync_desktop(&ui, &desktop_state.borrow());
    {
        let state = Rc::clone(&desktop_state);
        let weak = ui.as_weak();
        ui.on_desktop_drop(move |mask, positions| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            // positions 是 12 项 [x0,y0,x1,y1,...];mask 的第 i 位表示第 i 个图标被拖动
            let mut drops: Vec<(usize, f32, f32)> = Vec::new();
            for i in 0..desktop::COUNT {
                if mask & (1 << i) != 0 {
                    let x = slint::Model::row_data(&positions, i * 2).unwrap_or(0.0);
                    let y = slint::Model::row_data(&positions, i * 2 + 1).unwrap_or(0.0);
                    drops.push((i, x, y));
                }
            }
            state.borrow_mut().drop_icons(&drops);
            sync_desktop(&ui, &state.borrow());
        });
    }
    {
        // 右键菜单"查看":图标大小、自动排列、与网格对齐
        let state = Rc::clone(&desktop_state);
        let weak = ui.as_weak();
        ui.on_desktop_set_icon_size(move |n| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            state.borrow_mut().set_icon_size(desktop::IconSize::from_index(n));
            sync_desktop(&ui, &state.borrow());
        });
        let state = Rc::clone(&desktop_state);
        let weak = ui.as_weak();
        ui.on_desktop_set_auto_arrange(move |on| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            state.borrow_mut().set_auto_arrange(on);
            sync_desktop(&ui, &state.borrow());
        });
        let state = Rc::clone(&desktop_state);
        let weak = ui.as_weak();
        ui.on_desktop_set_align_grid(move |on| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            state.borrow_mut().set_align_grid(on);
            sync_desktop(&ui, &state.borrow());
        });
        // 右键菜单"排序方式"
        let state = Rc::clone(&desktop_state);
        let weak = ui.as_weak();
        ui.on_desktop_sort(move |n| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            state.borrow_mut().sort_by(desktop::SortKey::from_index(n));
            sync_desktop(&ui, &state.borrow());
        });
    }
    {
        let state = Rc::clone(&desktop_state);
        let weak = ui.as_weak();
        ui.on_desktop_arrange(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            state.borrow_mut().tidy();
            sync_desktop(&ui, &state.borrow());
        });
    }
    {
        let state = Rc::clone(&desktop_state);
        let weak = ui.as_weak();
        ui.on_desktop_area(move |width, height| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            // 窗口缩放/Dock 样式切换时工作区尺寸会变:图标放不下就整理,否则保持原位
            // 只有格子真的被整理过才回写:尺寸通知在拖动途中也可能到达,无条件回写会把正在拖的图标拉回旧位置
            let rearranged = state.borrow_mut().set_area(width, height);
            if rearranged {
                sync_desktop(&ui, &state.borrow());
            }
        });
    }

    // ---- 邮件 ----
    let mail_state = Rc::new(RefCell::new(mail::Mailbox::new()));
    sync_mail(&ui, &mail_state.borrow());
    {
        let state = Rc::clone(&mail_state);
        let weak = ui.as_weak();
        ui.on_mail_open_folder(move |code| {
            run_mail(&weak, &state, |m| m.open_folder(mail::Folder::from_code(code)));
        });
    }
    {
        let state = Rc::clone(&mail_state);
        let weak = ui.as_weak();
        ui.on_mail_select(move |id| run_mail(&weak, &state, |m| m.select(id)));
    }
    {
        let state = Rc::clone(&mail_state);
        let weak = ui.as_weak();
        ui.on_mail_archive(move || run_mail(&weak, &state, |m| m.archive_selected()));
    }
    {
        let state = Rc::clone(&mail_state);
        let weak = ui.as_weak();
        ui.on_mail_delete(move || run_mail(&weak, &state, |m| m.delete_selected()));
    }
    {
        let state = Rc::clone(&mail_state);
        let weak = ui.as_weak();
        ui.on_mail_restore(move || run_mail(&weak, &state, |m| m.restore_selected()));
    }
    {
        let state = Rc::clone(&mail_state);
        let weak = ui.as_weak();
        ui.on_mail_toggle_unread(move || run_mail(&weak, &state, |m| m.toggle_unread()));
    }
    {
        let state = Rc::clone(&mail_state);
        let weak = ui.as_weak();
        ui.on_mail_send(move |to, subject, body| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let result = state.borrow_mut().send(to.as_str(), subject.as_str(), body.as_str());
            sync_mail(&ui, &state.borrow());
            // 发送失败(收件人为空)时把原因显示在通知位上
            if let Err(reason) = result {
                ui.set_mail_notice(reason.into());
            }
        });
    }

    // ---- 地图 ----
    let maps_state = Rc::new(RefCell::new(maps::Maps::new()));
    sync_maps(&ui, &maps_state.borrow());
    {
        let state = Rc::clone(&maps_state);
        let weak = ui.as_weak();
        ui.on_maps_query(move |q| run_maps(&weak, &state, |m| m.set_query(q.as_str())));
    }
    {
        let state = Rc::clone(&maps_state);
        let weak = ui.as_weak();
        ui.on_maps_pick(move |index| run_maps(&weak, &state, |m| m.pick(index.max(0) as usize)));
    }
    {
        let state = Rc::clone(&maps_state);
        let weak = ui.as_weak();
        ui.on_maps_zoom_in(move || run_maps(&weak, &state, |m| m.zoom_in()));
    }
    {
        let state = Rc::clone(&maps_state);
        let weak = ui.as_weak();
        ui.on_maps_zoom_out(move || run_maps(&weak, &state, |m| m.zoom_out()));
    }
    {
        let state = Rc::clone(&maps_state);
        let weak = ui.as_weak();
        ui.on_maps_locate(move || run_maps(&weak, &state, |m| m.locate()));
    }

    // ---- 软件中心 ----
    let store_state = Rc::new(RefCell::new(store::Store::new()));
    sync_store(&ui, &store_state.borrow());
    {
        let state = Rc::clone(&store_state);
        let weak = ui.as_weak();
        ui.on_store_set_section(move |code| {
            run_store(&weak, &state, |s| s.set_section(store::Section::from_code(code)));
        });
    }
    {
        let state = Rc::clone(&store_state);
        let weak = ui.as_weak();
        ui.on_store_set_category(move |c| run_store(&weak, &state, |s| s.set_category(c)));
    }
    {
        let state = Rc::clone(&store_state);
        let weak = ui.as_weak();
        ui.on_store_query(move |q| run_store(&weak, &state, |s| s.set_query(q.as_str())));
    }
    {
        let state = Rc::clone(&store_state);
        let weak = ui.as_weak();
        ui.on_store_act(move |index| run_store(&weak, &state, |s| s.act(index.max(0) as usize)));
    }
    {
        let state = Rc::clone(&store_state);
        let weak = ui.as_weak();
        ui.on_store_update_all(move || run_store(&weak, &state, |s| s.update_all()));
    }
    // 安装/更新进度:每 80ms 推进一步。Timer 必须活到事件循环结束,所以绑定到局部变量。
    let store_timer = slint::Timer::default();
    {
        let state = Rc::clone(&store_state);
        let weak = ui.as_weak();
        store_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(80),
            move || {
                // 没有进行中的任务时不刷新界面,省掉每 80ms 一次的无谓重建
                if state.borrow().busy() {
                    run_store(&weak, &state, |s| s.tick());
                }
            },
        );
    }

    let calculator = Rc::new(RefCell::new(calc::Calculator::new()));

    // ---- 文本编辑 ----
    let editor_state = Rc::new(RefCell::new(editor::Editor::new()));
    sync_editor(&ui, &editor_state.borrow());
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_text_edited(move |text| run_editor(&weak, &state, |e| e.set_text(text.as_str())));
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_select_tab(move |index| {
            run_editor(&weak, &state, |e| e.select(index.max(0) as usize));
        });
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_close_tab(move |index| {
            run_editor(&weak, &state, |e| e.close(index.max(0) as usize));
        });
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_new_doc(move || run_editor(&weak, &state, |e| e.new_doc()));
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_save(move || run_editor(&weak, &state, |e| e.save()));
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_undo(move || run_editor(&weak, &state, |e| { e.undo(); }));
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_redo(move || run_editor(&weak, &state, |e| { e.redo(); }));
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_cursor(move |offset| run_editor(&weak, &state, |e| e.set_cursor(offset)));
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_find_changed(move |query| {
            run_editor(&weak, &state, |e| e.set_find(query.as_str()));
        });
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_find_next(move || run_editor(&weak, &state, |e| e.next_match()));
    }
    {
        let state = Rc::clone(&editor_state);
        let weak = ui.as_weak();
        ui.on_editor_find_prev(move || run_editor(&weak, &state, |e| e.prev_match()));
    }

    // ---- 任务监视器 ----
    let monitor_state = Rc::new(RefCell::new(monitor::Monitor::new()));
    sync_monitor(&ui, &monitor_state.borrow());
    {
        let state = Rc::clone(&monitor_state);
        let weak = ui.as_weak();
        ui.on_monitor_sort(move |key| {
            run_monitor(&weak, &state, |m| m.set_sort(monitor::SortKey::from_code(key)));
        });
    }
    {
        let state = Rc::clone(&monitor_state);
        let weak = ui.as_weak();
        ui.on_monitor_select(move |pid| run_monitor(&weak, &state, |m| m.select(pid)));
    }
    {
        let state = Rc::clone(&monitor_state);
        let weak = ui.as_weak();
        ui.on_monitor_end(move || {
            run_monitor(&weak, &state, |m| {
                let _ = m.end_selected();
            });
        });
    }
    // 每秒推进一次模拟数据。Timer 必须活到事件循环结束,所以绑定到局部变量。
    let monitor_timer = slint::Timer::default();
    {
        let state = Rc::clone(&monitor_state);
        let weak = ui.as_weak();
        monitor_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_secs(1),
            move || run_monitor(&weak, &state, |m| m.tick()),
        );
    }
    let photos_state = Rc::new(RefCell::new(photos::Photos::new()));
    sync_photos(&ui, &photos_state.borrow());
    {
        let state = Rc::clone(&photos_state);
        let weak = ui.as_weak();
        ui.on_photo_previous(move || run_photos(&weak, &state, |p| p.prev()));
    }
    {
        let state = Rc::clone(&photos_state);
        let weak = ui.as_weak();
        ui.on_photo_next(move || run_photos(&weak, &state, |p| p.next()));
    }
    {
        let state = Rc::clone(&photos_state);
        let weak = ui.as_weak();
        ui.on_photo_zoom_in(move || run_photos(&weak, &state, |p| p.zoom_in()));
    }
    {
        let state = Rc::clone(&photos_state);
        let weak = ui.as_weak();
        ui.on_photo_zoom_out(move || run_photos(&weak, &state, |p| p.zoom_out()));
    }
    {
        let state = Rc::clone(&photos_state);
        let weak = ui.as_weak();
        ui.on_photo_rotate(move || run_photos(&weak, &state, |p| p.rotate()));
    }
    {
        let state = Rc::clone(&photos_state);
        let weak = ui.as_weak();
        ui.on_photo_reset_view(move || run_photos(&weak, &state, |p| p.reset_view()));
    }
    {
        let state = Rc::clone(&photos_state);
        let weak = ui.as_weak();
        ui.on_photo_select(move |index| {
            run_photos(&weak, &state, |p| p.select(index.max(0) as usize))
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_photo_toggle_info(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_photo_show_info(!ui.get_photo_show_info());
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_photo_toggle_strip(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_photo_show_strip(!ui.get_photo_show_strip());
            }
        });
    }

    sync_calc(&ui, &calculator.borrow());
    let calc_handle = Rc::clone(&calculator);
    let ui_calc = ui.as_weak();
    ui.on_calc_key(move |key| {
        let Some(ui) = ui_calc.upgrade() else {
            return;
        };
        {
            let mut state = calc_handle.borrow_mut();
            match key {
                0..=9 => state.digit(&key.to_string()),
                10 => state.dot(),
                11..=14 => {
                    if let Some(op) = calc::Op::from_code(key - 10) {
                        state.operator(op);
                    }
                }
                15 => state.equals(),
                16 => state.backspace(),
                17 => state.negate(),
                18 => state.percent(),
                19 => state.clear_entry(),
                _ => {}
            }
        }
        sync_calc(&ui, &calc_handle.borrow());
    });

    ui.on_run_command(move |command| {
        let Some(ui) = ui_handle.upgrade() else {
            return;
        };
        let command = command.trim();
        if command == "clear" {
            push_terminal(&ui, "");
            ui.set_terminal_input("".into());
            return;
        }

        let response = model::terminal_response(command);
        let mut output = ui.get_terminal_output().to_string();
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str("aurora@desktop:~$ ");
        output.push_str(command);
        output.push('\n');
        if !response.is_empty() {
            output.push_str(&response);
            output.push('\n');
        }
        output.push_str("aurora@desktop:~$ ");
        push_terminal(&ui, &output);
        ui.set_terminal_input("".into());
    });

    ui.on_quit(move || {
        if let Err(error) = slint::quit_event_loop() {
            eprintln!("failed to quit event loop: {error}");
        }
    });

    ui.run()
}
