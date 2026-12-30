use crate::config::{Config, HotkeyConfig};
use crate::search::SearchTuning;
use crate::themes;
use gpui::prelude::*;
use gpui::*;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use std::sync::Arc;

/// Keys that are pure modifier presses and cannot form a hotkey by themselves.
const MODIFIER_KEYS: &[&str] = &[
    "shift",
    "control",
    "alt",
    "altgraph",
    "super",
    "cmd",
    "platform",
    "function",
    "fn",
    "capslock",
    "caps_lock",
];

/// Outcome of the last plugin install, shared with the background task that
/// performs it (which must not touch the view directly).
#[derive(Clone, PartialEq)]
struct InstallStatus {
    message: String,
    failed: bool,
}

pub struct SettingsView {
    /// Which page the sidebar is showing.
    page: SettingsPage,
    hotkey: HotkeyConfig,
    recording: bool,
    saved_at: Option<String>,
    /// The scoring knobs currently in effect, mirrored by `sliders`.
    tuning: SearchTuning,
    tuning_saved_at: Option<String>,
    sliders: TuningSliders,
    /// Cached plugin rows. Refreshed from a timer (and opportunistically from
    /// render) so painting never waits on the plugin lock, which a runaway
    /// plugin can hold for an unbounded time.
    plugin_rows: Vec<PluginRowView>,
    /// Plugins parked in `legacy/`, refreshed with the rows above.
    legacy_rows: Vec<LegacyRowView>,
    /// Plugin whose delete button has been clicked once and is waiting for a
    /// second click: deleting is destructive, and a modal confirmation would be
    /// an AppKit modal loop inside a gpui update, which aborts the app.
    pending_delete: Option<String>,
    /// Last plugin-install message, written by the install task and read by the
    /// refresh timer.
    install_status: Arc<std::sync::Mutex<Option<InstallStatus>>>,
    /// Answer of the open panel, written by its completion block (which must not
    /// touch gpui) and read by the refresh timer.
    pending_pick: crate::file_picker::PickSlot,
    /// Whether the open panel is on screen, so the button cannot stack panels.
    pick_open: bool,
    /// The message currently on screen, so the timer only redraws on change.
    install_status_shown: Option<InstallStatus>,
    _keystroke_subscription: Subscription,
    _plugin_refresh_task: Task<()>,
    _tuning_subscriptions: Vec<Subscription>,
}

/// The seven sliders of the search-tuning section, in display order.
struct TuningSliders {
    threshold_1: Entity<SliderState>,
    threshold_2: Entity<SliderState>,
    threshold_3: Entity<SliderState>,
    match_mid: Entity<SliderState>,
    pen_transpose: Entity<SliderState>,
    bundle_weight: Entity<SliderState>,
    usage_boost_max: Entity<SliderState>,
}

impl TuningSliders {
    fn values(&self, cx: &App) -> SearchTuning {
        let value = |state: &Entity<SliderState>| -> u32 {
            let raw = match state.read(cx).value() {
                SliderValue::Single(value) => value,
                SliderValue::Range(_, end) => end,
            };
            raw.round().max(0.0) as u32
        };
        SearchTuning {
            threshold_1: value(&self.threshold_1),
            threshold_2: value(&self.threshold_2),
            threshold_3: value(&self.threshold_3),
            match_mid: value(&self.match_mid),
            pen_transpose: value(&self.pen_transpose),
            bundle_weight: value(&self.bundle_weight),
            usage_boost_max: value(&self.usage_boost_max),
        }
        .clamped()
    }

    fn set(&self, tuning: SearchTuning, window: &mut Window, cx: &mut App) {
        let pairs = [
            (&self.threshold_1, tuning.threshold_1),
            (&self.threshold_2, tuning.threshold_2),
            (&self.threshold_3, tuning.threshold_3),
            (&self.match_mid, tuning.match_mid),
            (&self.pen_transpose, tuning.pen_transpose),
            (&self.bundle_weight, tuning.bundle_weight),
            (&self.usage_boost_max, tuning.usage_boost_max),
        ];
        for (state, value) in pairs {
            state.update(cx, |state, cx| {
                state.set_value(value as f32, window, cx);
            });
        }
    }
}

/// Snapshot row of the usage history for rendering.
struct UsageRowView {
    display: String,
    count: u32,
    age: String,
}

/// "刚刚" / "12 分钟前" / "3 小时前" / "2 天前" / "5 个月前".
fn humanize_age(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match seconds {
        0..=59 => "刚刚".to_string(),
        60..=3599 => format!("{} 分钟前", seconds / 60),
        3600..=86_399 => format!("{} 小时前", seconds / 3600),
        86_400..=2_591_999 => format!("{} 天前", seconds / 86_400),
        _ => format!("{} 个月前", seconds / 2_592_000),
    }
}

/// Snapshot row of a plugin for rendering.
#[derive(Clone, PartialEq)]
struct PluginRowView {
    /// Path relative to the plugins directory; also the configuration key.
    file_name: String,
    /// What the plugin calls itself (else the file stem).
    name: String,
    version: Option<String>,
    author: Option<String>,
    license: Option<String>,
    repository: Option<String>,
    description: Option<String>,
    /// `1.3.0 – 2.0.0` when the plugin declares a supported range.
    range: Option<String>,
    enabled: bool,
    /// Whether a Lua runtime is loaded for this plugin right now.
    loaded: bool,
    error: Option<String>,
}

/// A plugin parked in `legacy/` because this build is outside its range.
#[derive(Clone, PartialEq)]
struct LegacyRowView {
    file_name: String,
    name: String,
    version: Option<String>,
    range: Option<String>,
    reason: String,
}

impl SettingsView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = Config::load();

        // Observe every keystroke in this window regardless of focus or
        // component key bindings — required for reliable hotkey recording.
        // (Raw on_key_down listeners only fire after action bindings had a
        // chance to consume the key.)
        let keystroke_subscription = cx.observe_keystrokes(Self::on_any_keystroke);

        // Poll the plugin manager for a cheap, non-blocking state snapshot.
        // Enabling a plugin loads Lua, so the manager lock must never be taken
        // on the UI thread.
        let plugin_refresh_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let alive = this
                    .update(cx, |view, cx| {
                        let rows_changed = view.refresh_plugin_rows(cx);
                        let status_changed = view.refresh_install_status();
                        let picked = view.refresh_picked_file(cx);
                        if rows_changed || status_changed || picked {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break; // the control panel is gone
                }
            }
        });

        // One slider per scoring knob; moving one saves the whole set.
        let tuning = crate::search_tuning(cx);
        let slider = |cx: &mut Context<Self>, value: u32, max: u32, step: f32| {
            cx.new(|_| {
                SliderState::new()
                    .min(0.0)
                    .max(max as f32)
                    .step(step)
                    .default_value(value as f32)
            })
        };
        let sliders = TuningSliders {
            threshold_1: slider(cx, tuning.threshold_1, 1000, 10.0),
            threshold_2: slider(cx, tuning.threshold_2, 1000, 10.0),
            threshold_3: slider(cx, tuning.threshold_3, 1000, 10.0),
            match_mid: slider(cx, tuning.match_mid, 1000, 10.0),
            pen_transpose: slider(cx, tuning.pen_transpose, 1000, 10.0),
            bundle_weight: slider(cx, tuning.bundle_weight, 1000, 10.0),
            usage_boost_max: slider(cx, tuning.usage_boost_max, 200, 5.0),
        };
        let mut tuning_subscriptions = Vec::new();
        for state in [
            &sliders.threshold_1,
            &sliders.threshold_2,
            &sliders.threshold_3,
            &sliders.match_mid,
            &sliders.pen_transpose,
            &sliders.bundle_weight,
            &sliders.usage_boost_max,
        ] {
            tuning_subscriptions.push(cx.subscribe(
                state,
                |view, _state, event: &SliderEvent, cx| {
                    view.on_tuning_changed(event, cx);
                },
            ));
        }

        let mut view = Self {
            page: SettingsPage::General,
            hotkey: config.hotkey,
            recording: false,
            saved_at: None,
            tuning,
            tuning_saved_at: None,
            sliders,
            plugin_rows: Vec::new(),
            legacy_rows: Vec::new(),
            pending_delete: None,
            install_status: Arc::new(std::sync::Mutex::new(None)),
            install_status_shown: None,
            pending_pick: crate::file_picker::new_slot(),
            pick_open: false,
            _keystroke_subscription: keystroke_subscription,
            _plugin_refresh_task: plugin_refresh_task,
            _tuning_subscriptions: tuning_subscriptions,
        };
        view.refresh_plugin_rows(cx);
        view
    }

    /// A slider moved: apply the whole set live and persist it.
    fn on_tuning_changed(&mut self, _event: &SliderEvent, cx: &mut Context<Self>) {
        let tuning = self.sliders.values(cx);
        if tuning == self.tuning {
            return; // dragging within one step changes nothing
        }
        self.tuning = tuning;
        crate::set_search_tuning(cx, tuning);
        self.tuning_saved_at = Some(
            match crate::config::modify(|config| config.search = tuning) {
                Ok(()) => "已保存 ✓".to_string(),
                Err(e) => format!("保存失败: {e}"),
            },
        );
        cx.notify();
    }

    /// Put every knob back to its default.
    fn reset_tuning(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let defaults = SearchTuning::default();
        self.sliders.set(defaults, window, cx);
        self.tuning = defaults;
        crate::set_search_tuning(cx, defaults);
        self.tuning_saved_at = Some(
            match crate::config::modify(|config| config.search = defaults) {
                Ok(()) => "已恢复默认 ✓".to_string(),
                Err(e) => format!("保存失败: {e}"),
            },
        );
        cx.notify();
    }

    /// The apps with a launch history, best first, resolved to their current
    /// display name.
    fn usage_rows(&self, cx: &App) -> Vec<UsageRowView> {
        let usage = crate::usage_store(cx);
        let now = crate::usage::now_unix();
        let apps = crate::app_index(cx);
        usage
            .top(10, now)
            .into_iter()
            .map(|(path, entry)| {
                let display = apps
                    .iter()
                    .find(|app| app.path == path)
                    .map(|app| app.display_name.clone())
                    .unwrap_or_else(|| {
                        if entry.name.is_empty() {
                            path.clone()
                        } else {
                            entry.name.clone()
                        }
                    });
                UsageRowView {
                    display,
                    count: entry.count,
                    age: humanize_age(now - entry.last_used),
                }
            })
            .collect()
    }

    /// One labelled slider row.
    fn render_knob(
        &self,
        label: &str,
        hint: &str,
        value: u32,
        state: &Entity<SliderState>,
        pal: &themes::Palette,
    ) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .pt_3()
            .pb(px(14.0))
            .border_b_1()
            .border_color(pal.line_muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(pal.text)
                            .child(label.to_string()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .font_family("Menlo")
                            .text_color(pal.muted)
                            .child(value.to_string()),
                    ),
            )
            .child(
                Slider::new(state)
                    .w_full()
                    .rounded(px(0.))
                    .bg(pal.primary)
                    .text_color(pal.primary),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(pal.muted)
                    .child(hint.to_string()),
            )
    }

    fn start_recording(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        // Toggle: click again (button reads "取消") to stop recording.
        self.recording = !self.recording;
        self.saved_at = None;
        cx.notify();
    }

    /// Global keystroke observer: captures the hotkey while recording, and
    /// closes the panel on Esc otherwise.
    fn on_any_keystroke(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.recording {
            // Esc closes the control panel.
            if event.keystroke.key == "escape"
                && event.keystroke.modifiers.number_of_modifiers() == 0
                && crate::is_settings_window(cx, window.window_handle())
            {
                cx.stop_propagation();
                crate::dismiss_settings(window, cx);
            }
            return;
        }

        // Swallow every key while recording so nothing else reacts.
        cx.stop_propagation();

        let keystroke = &event.keystroke;
        let key = keystroke.key.to_lowercase();

        // Ignore bare modifier presses.
        if key.is_empty() || MODIFIER_KEYS.contains(&key.as_str()) {
            return;
        }

        // Esc without modifiers cancels recording.
        if key == "escape"
            && !keystroke.modifiers.control
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.platform
        {
            self.recording = false;
            self.saved_at = Some("已取消录制".to_string());
            cx.notify();
            return;
        }

        let mut mods = Vec::new();
        if keystroke.modifiers.platform {
            mods.push("super".to_string());
        }
        if keystroke.modifiers.shift {
            mods.push("shift".to_string());
        }
        if keystroke.modifiers.alt {
            mods.push("alt".to_string());
        }
        if keystroke.modifiers.control {
            mods.push("ctrl".to_string());
        }

        // Require at least one command modifier: shift-only combinations would
        // register ordinary upper-case typing as a global shortcut.
        if !(keystroke.modifiers.platform || keystroke.modifiers.alt || keystroke.modifiers.control)
        {
            self.saved_at = Some("需要至少一个 ⌘/⌥/⌃（仅 ⇧ 会拦截普通输入）".to_string());
            cx.notify();
            return;
        }

        if crate::hotkey::parse_code(&key).is_none() {
            self.saved_at = Some(format!("不支持的按键: {key}"));
            cx.notify();
            return;
        }

        let hk = HotkeyConfig { mods, key };
        match crate::hotkey::hotkey_from_config(&hk) {
            Ok(hot_key) => match crate::apply_hotkey(cx, hot_key) {
                Ok(()) => match crate::config::modify(|config| {
                    config.hotkey = hk.clone();
                }) {
                    Ok(()) => {
                        self.hotkey = hk;
                        self.saved_at = Some("已保存 ✓".to_string());
                    }
                    Err(e) => {
                        // The new combo is live but could not be persisted.
                        // Re-register the combo the config still holds so the
                        // panel, the running hotkey and the file stay
                        // consistent instead of diverging until restart.
                        let rollback = crate::reregister_current(cx);
                        self.saved_at = Some(match rollback {
                            Ok(()) => format!("保存失败: {e}，已恢复原快捷键"),
                            Err(re) => format!("保存失败: {e}；恢复原快捷键失败: {re}"),
                        });
                    }
                },
                Err(e) => {
                    self.saved_at = Some(format!("注册失败: {e}，可能被其他应用占用"));
                    // Restore tracking of the previous combo since we may have
                    // unregistered it before the failed register.
                    let _ = crate::reregister_current(cx);
                }
            },
            Err(e) => self.saved_at = Some(format!("无效快捷键: {e}")),
        }

        self.recording = false;
        cx.notify();
    }

    fn render_theme_row(
        &self,
        id: &str,
        label: &str,
        is_active: bool,
        pal: &themes::Palette,
        stem: Option<String>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let entity = cx.entity();
        div()
            .id(SharedString::from(format!("theme-row-{id}")))
            .flex_shrink_0()
            .relative()
            .flex()
            .items_center()
            .gap_3()
            .py_3()
            .pl_3()
            .pr_2()
            .overflow_hidden()
            .bg(if is_active {
                pal.selected
            } else {
                gpui::transparent_black()
            })
            .border_b_1()
            .border_color(pal.line_muted)
            .hover(|s| s.bg(pal.hover))
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(2.0))
                    .bg(if is_active {
                        pal.text
                    } else {
                        gpui::transparent_black()
                    }),
            )
            .child(
                div().flex_1().min_w(px(0.)).overflow_hidden().child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::MEDIUM)
                        .whitespace_nowrap()
                        .truncate()
                        .text_color(if is_active { pal.text } else { pal.text_2 })
                        .child(label.to_string()),
                ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .whitespace_nowrap()
                    .text_color(pal.text)
                    .child(if is_active { "当前" } else { "" }),
            )
            .on_click(move |_, _, cx| {
                let result = themes::set_active(cx, stem.clone());
                entity.update(cx, |_, cx| {
                    if let Err(e) = result {
                        eprintln!("[theme] switch failed: {e:#}");
                    }
                    cx.notify();
                });
            })
    }

    /// Refresh the cached plugin rows when the manager lock happens to be
    /// free. Returns whether anything changed. `try_lock` is what keeps the UI
    /// responsive: while a plugin is executing, the panel simply keeps showing
    /// the previous snapshot instead of blocking on the lock.
    fn refresh_plugin_rows(&mut self, cx: &App) -> bool {
        let manager = crate::plugin_manager(cx);
        let Ok(manager) = manager.try_lock() else {
            return false;
        };
        let rows: Vec<PluginRowView> = manager
            .plugins
            .iter()
            .map(|p| PluginRowView {
                file_name: p.file_name.clone(),
                name: p.display_name().to_string(),
                version: p.info.version.clone(),
                author: p.info.author.clone(),
                license: p.info.license.clone(),
                repository: p.info.repository.clone(),
                description: p.info.description.clone(),
                range: crate::plugins::range_text(&p.info),
                enabled: p.enabled,
                loaded: p.runtime_loaded(),
                error: p.error.clone(),
            })
            .collect();
        let legacy: Vec<LegacyRowView> = manager
            .legacy
            .iter()
            .map(|p| LegacyRowView {
                file_name: p.file_name.clone(),
                name: p.info.name.clone(),
                version: p.info.version.clone(),
                range: crate::plugins::range_text(&p.info),
                reason: p.reason.clone(),
            })
            .collect();
        if rows == self.plugin_rows && legacy == self.legacy_rows {
            return false;
        }
        self.plugin_rows = rows;
        self.legacy_rows = legacy;
        // A row that disappeared (deleted, or moved by the installer) must not
        // keep a half-armed delete around.
        if let Some(pending) = &self.pending_delete
            && !self.plugin_rows.iter().any(|row| &row.file_name == pending)
            && !self.legacy_rows.iter().any(|row| &row.file_name == pending)
        {
            self.pending_delete = None;
        }
        true
    }

    /// First click arms the delete, the second one performs it.
    fn request_delete(&mut self, file_name: &str, cx: &mut Context<Self>) {
        if self.pending_delete.as_deref() != Some(file_name) {
            self.pending_delete = Some(file_name.to_string());
            cx.notify();
            return;
        }
        self.pending_delete = None;
        let pm = crate::plugin_manager(cx);
        let file_name = file_name.to_string();
        let task_name = file_name.clone();
        let status = self.install_status.clone();
        // Removing the file touches the disk and the configuration, so it runs
        // off the UI thread and the refresh timer reports the outcome.
        cx.background_executor()
            .spawn(async move {
                let outcome = match pm
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .delete(&task_name)
                {
                    Ok(()) => InstallStatus {
                        message: format!("已删除 {task_name}"),
                        failed: false,
                    },
                    Err(e) => InstallStatus {
                        message: format!("删除失败: {e:#}"),
                        failed: true,
                    },
                };
                *status.lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
            })
            .detach();
        self.set_install_status(InstallStatus {
            message: format!("正在删除 {file_name}…"),
            failed: false,
        });
        cx.notify();
    }

    /// Pick up the message the install task left behind.
    fn refresh_install_status(&mut self) -> bool {
        let current = self
            .install_status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if current == self.install_status_shown {
            return false;
        }
        self.install_status_shown = current;
        true
    }

    /// Ask for a `.lua` file. The panel is presented asynchronously; the answer
    /// arrives via `refresh_picked_file`, because the completion block runs in
    /// AppKit's event delivery where touching gpui re-enters a running update.
    fn install_plugin_from_picker(&mut self, cx: &mut Context<Self>) {
        if self.pick_open {
            return; // a panel is already on screen
        }
        let start_dir = crate::plugins::plugins_dir();
        crate::file_picker::pick_file(
            "选择要安装的插件脚本（.lua）",
            "安装",
            "lua",
            start_dir.as_deref(),
            self.pending_pick.clone(),
        );
        self.pick_open = true;
        cx.notify();
    }

    /// Start installing the file the user chose, if they have chosen one.
    fn refresh_picked_file(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(outcome) = crate::file_picker::take_outcome(&self.pending_pick) else {
            return false;
        };
        self.pick_open = false;
        match outcome {
            crate::file_picker::PickOutcome::Cancelled => {
                self.set_install_status(InstallStatus {
                    message: "已取消安装".to_string(),
                    failed: false,
                });
            }
            crate::file_picker::PickOutcome::Picked(source) => {
                self.start_install(source, cx);
            }
        }
        true
    }

    /// Copy the script into the plugins directory and load it.
    ///
    /// The copy and the Lua load happen on a background thread; the refresh
    /// timer reports the outcome.
    fn start_install(&mut self, source: std::path::PathBuf, cx: &mut Context<Self>) {
        let name = source
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| source.display().to_string());
        self.set_install_status(InstallStatus {
            message: format!("正在安装 {name}…"),
            failed: false,
        });
        cx.notify();

        let pm = crate::plugin_manager(cx);
        let status = self.install_status.clone();
        cx.background_executor()
            .spawn(async move {
                let outcome = match crate::plugins::install_script(&source) {
                    Ok(installed) => {
                        // A plugin the user had switched off under the same name
                        // must not keep the freshly installed copy off, and the
                        // runtimes of the other plugins stay untouched.
                        let file_name = installed.file_name.clone();
                        if let Err(e) = crate::config::modify(|config| {
                            config.plugins.insert(file_name.clone(), true);
                        }) {
                            eprintln!("[plugin] failed to enable {file_name}: {e:#}");
                        }
                        // The other versions of the same plugin (same author and
                        // name) are switched off, so one plugin means one active
                        // version instead of two identical rows.
                        let (loaded_error, superseded) = {
                            let mut manager = pm.lock().unwrap_or_else(|e| e.into_inner());
                            let superseded = manager.adopt_installed(&installed);
                            let error = match manager.load_installed(&file_name) {
                                Err(e) => Some(format!("{e:#}")),
                                Ok(()) => manager
                                    .plugins
                                    .iter()
                                    .find(|plugin| plugin.file_name == file_name)
                                    .and_then(|plugin| plugin.error.clone()),
                            };
                            (error, superseded)
                        };
                        let mut message = if installed.replaced {
                            format!("已更新 {file_name}")
                        } else {
                            format!("已安装 {file_name}")
                        };
                        if !superseded.is_empty() {
                            message.push_str(&format!(
                                "；同插件的旧版本已停用：{}",
                                superseded.join("、")
                            ));
                        }
                        match loaded_error {
                            Some(error) => InstallStatus {
                                message: format!("{message}，但加载失败: {error}"),
                                failed: true,
                            },
                            None => InstallStatus {
                                message,
                                failed: false,
                            },
                        }
                    }
                    Err(e) => InstallStatus {
                        message: format!("安装失败: {e:#}"),
                        failed: true,
                    },
                };
                *status.lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
            })
            .detach();
    }

    fn set_install_status(&mut self, status: InstallStatus) {
        *self
            .install_status
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(status.clone());
        self.install_status_shown = Some(status);
    }

    fn render_plugin_row(
        &self,
        plugin: &PluginRowView,
        pal: &crate::themes::Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let entity = cx.entity();
        let file_name = plugin.file_name.clone();

        let status_text = if let Some(err) = &plugin.error {
            format!("出错: {err}")
        } else if !plugin.enabled {
            "已停用".to_string()
        } else if !plugin.loaded {
            "未加载".to_string()
        } else {
            "运行中".to_string()
        };
        let status_color = if plugin.error.is_some() {
            pal.danger
        } else if plugin.enabled && plugin.loaded {
            pal.ok
        } else {
            pal.muted
        };

        // The location is what the installer, the toggle and the delete button
        // work with, so it gets its own line; the rest of the metadata follows.
        let location = plugin.file_name.clone();
        let mut details: Vec<String> = Vec::new();
        if let Some(author) = &plugin.author {
            details.push(format!("作者 {author}"));
        }
        if let Some(license) = &plugin.license {
            details.push(license.clone());
        }
        if let Some(range) = &plugin.range {
            details.push(format!("需要 Touchery {range}"));
        }
        if let Some(description) = &plugin.description {
            details.push(description.clone());
        }
        let details = details.join(" · ");

        let title = match &plugin.version {
            Some(version) => format!("{} {version}", plugin.name),
            None => plugin.name.clone(),
        };

        let mut row = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_3()
            .py_3()
            .overflow_hidden()
            .border_b_1()
            .border_color(pal.line_muted)
            .child(
                // Name column: flex_1 so it shrinks instead of pushing the
                // status/switch out of the row.
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_y_0p5()
                    .overflow_hidden()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .truncate()
                            .text_color(pal.text)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_family("Menlo")
                            .whitespace_nowrap()
                            .truncate()
                            .text_color(pal.muted)
                            .child(location.clone()),
                    )
                    .children((!details.is_empty()).then(|| {
                        div()
                            .text_size(px(12.0))
                            .whitespace_nowrap()
                            .truncate()
                            .text_color(pal.muted)
                            .child(details.clone())
                    })),
            );

        if let Some(repository) = plugin.repository.clone() {
            row = row.child(
                div()
                    .id(SharedString::from(format!("plugin-repo-{file_name}")))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(pal.link)
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(move |_, _, cx: &mut App| {
                        let repository = repository.clone();
                        // `open` waits for LaunchServices, so reaping it here
                        // keeps a zombie from piling up if the user clicks
                        // around.
                        cx.background_executor()
                            .spawn(async move {
                                let _ =
                                    std::process::Command::new("open").arg(&repository).status();
                            })
                            .detach();
                    })
                    .child("仓库"),
            );
        }

        // Reveal the file in Finder: the location above is relative to the
        // plugins directory, and this is how the user gets to it.
        let reveal_name = file_name.clone();
        row = row.child(
            div()
                .id(SharedString::from(format!("plugin-reveal-{file_name}")))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(pal.link)
                .cursor_pointer()
                .hover(|style| style.underline())
                .on_click(move |_, _, cx: &mut App| {
                    let name = reveal_name.clone();
                    cx.background_executor()
                        .spawn(async move {
                            if let Some(dir) = crate::plugins::plugins_dir() {
                                let _ = std::process::Command::new("open")
                                    .arg("-R")
                                    .arg(dir.join(name))
                                    .status();
                            }
                        })
                        .detach();
                })
                .child("显示"),
        );

        // Destructive, so the first click only arms it.
        let armed = self.pending_delete.as_deref() == Some(file_name.as_str());
        let delete_name = file_name.clone();
        row = row.child(
            Button::new(SharedString::from(format!("plugin-delete-{file_name}")))
                .label(if armed { "确认删除" } else { "删除" })
                .compact()
                .when(armed, |button| button.outline())
                .when(!armed, |button| button.ghost())
                .text_color(pal.danger)
                .hover(|style| {
                    let style = style.text_color(pal.danger);
                    if armed {
                        style.border_color(pal.danger)
                    } else {
                        style.bg(pal.hover)
                    }
                })
                .on_click(cx.listener(move |view, _: &ClickEvent, _window, cx| {
                    view.request_delete(&delete_name, cx);
                })),
        );

        // The status and the switch close the row; the chain itself is the
        // function's value.
        row.child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .max_w(px(150.0))
                .overflow_hidden()
                .child(
                    div()
                        .size(px(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(status_color),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .whitespace_nowrap()
                        .truncate()
                        .text_color(status_color)
                        .child(status_text),
                ),
        )
        .child(industrial_switch(
            SharedString::from(format!("plugin-toggle-{file_name}")),
            plugin.enabled,
            pal,
            move |checked, _window, cx| {
                let pm = crate::plugin_manager(cx);
                let file_name_for_task = file_name.clone();
                // Loading/unloading a plugin runs its Lua, so it must
                // not happen on the UI thread; the refresh timer above
                // picks up the outcome.
                cx.background_executor()
                    .spawn(async move {
                        let result = pm
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .set_enabled(&file_name_for_task, checked);
                        if let Err(e) = result {
                            eprintln!("[plugin] toggle failed: {e:#}");
                        }
                    })
                    .detach();
                // Reflect the click immediately; a later refresh
                // corrects the row if the change did not stick.
                entity.update(cx, |view, cx| {
                    if let Some(row) = view
                        .plugin_rows
                        .iter_mut()
                        .find(|row| row.file_name == file_name)
                    {
                        row.enabled = checked;
                    }
                    cx.notify();
                });
            },
        ))
    }
}

/// Which page of the control panel is showing; the sidebar switches between
/// them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    General,
    Hotkey,
    Search,
    Usage,
    Themes,
    Plugins,
}

impl SettingsPage {
    const ALL: [SettingsPage; 6] = [
        SettingsPage::General,
        SettingsPage::Hotkey,
        SettingsPage::Search,
        SettingsPage::Usage,
        SettingsPage::Themes,
        SettingsPage::Plugins,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsPage::General => "通用",
            SettingsPage::Hotkey => "快捷键",
            SettingsPage::Search => "搜索",
            SettingsPage::Usage => "使用记录",
            SettingsPage::Themes => "主题",
            SettingsPage::Plugins => "插件",
        }
    }
}

/// Sidebar width, matching the Industrial Desktop shell.
const SIDEBAR_WIDTH: f32 = 200.0;

/// A section heading inside a page. Long paths are kept on one line and
/// ellipsized instead of stretching the column.
fn section_title(text: String, pal: &themes::Palette) -> impl IntoElement {
    div().flex_shrink_0().overflow_hidden().child(
        div()
            .text_size(px(18.0))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .truncate()
            .text_color(pal.text)
            .child(text),
    )
}

/// A settings row: title, hint and a trailing control, 56-ish pixels tall and
/// never squeezed by the scrolling column.
fn setting_row(
    pal: &themes::Palette,
    title: &str,
    hint: &str,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_4()
        .py_3()
        .overflow_hidden()
        .border_b_1()
        .border_color(pal.line_muted)
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_y_0p5()
                .overflow_hidden()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .whitespace_nowrap()
                        .truncate()
                        .text_color(pal.text)
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .whitespace_nowrap()
                        .truncate()
                        .text_color(pal.muted)
                        .child(hint.to_string()),
                ),
        )
        .child(control)
}

fn feedback_color(message: &str, pal: &themes::Palette) -> Hsla {
    if message.starts_with("已保存") || message.starts_with("已恢复默认") {
        pal.ok
    } else if message.starts_with("已取消") {
        pal.muted
    } else {
        pal.danger
    }
}

fn status_line(message: String, color: Hsla) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(12.0))
        .text_color(color)
        .child(div().size(px(6.0)).flex_shrink_0().rounded_full().bg(color))
        .child(message)
}

/// A square, shadow-free switch in the Industrial Desktop grammar. The stock
/// gpui-component switch always paints a rounded, shadowed thumb, so the two
/// appearance rules the design forbids would survive even with radius set to 0.
fn industrial_switch(
    id: impl Into<SharedString>,
    checked: bool,
    pal: &themes::Palette,
    on_click: impl Fn(bool, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .flex_shrink_0()
        .w(px(32.0))
        .h(px(18.0))
        .p(px(2.0))
        .flex()
        .items_center()
        .border_1()
        .border_color(if checked { pal.primary } else { pal.line_muted })
        .bg(if checked {
            pal.primary
        } else {
            pal.surface_muted
        })
        .cursor_pointer()
        .child(
            div()
                .size(px(12.0))
                .ml(if checked { px(12.0) } else { px(0.0) })
                .bg(if checked { pal.on_primary } else { pal.text_2 }),
        )
        .on_click(move |_: &ClickEvent, window, cx| on_click(!checked, window, cx))
}

impl SettingsView {
    /// Sidebar: the app name and one entry per page, with the row counts that
    /// are worth showing at a glance.
    fn render_sidebar(&self, pal: &themes::Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.page;
        let usage_count = crate::usage_store(cx).count();
        let plugin_count = self.plugin_rows.len();
        let entity = cx.entity();

        let mut nav = div().flex().flex_col().gap_1().px_2().pb_3();
        for page in SettingsPage::ALL {
            let active = page == selected;
            let count = match page {
                SettingsPage::Usage => Some(usage_count),
                SettingsPage::Plugins => Some(plugin_count),
                _ => None,
            };
            let entity = entity.clone();
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("settings-nav-{}", page.label())))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px(px(10.0))
                    .py(px(5.0))
                    .cursor_pointer()
                    .when(active, |row| row.bg(pal.selected))
                    .when(!active, |row| row.hover(|row| row.bg(pal.hover)))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if active { pal.text } else { pal.text_2 })
                            .child(page.label()),
                    )
                    .children(count.filter(|n| *n > 0).map(|n| {
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .font_family("Menlo")
                            .text_color(pal.muted)
                            .child(n.to_string())
                    }))
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |view, cx| {
                            view.page = page;
                            cx.notify();
                        });
                    }),
            );
        }

        div()
            .flex_shrink_0()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .bg(pal.bg)
            .border_r_1()
            .border_color(pal.line)
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(18.0))
                    .pt(px(16.0))
                    .pb_4()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(18.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(pal.text)
                                    .child("Touchery"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_family("Menlo")
                                    .text_color(pal.muted)
                                    .child(env!("CARGO_PKG_VERSION")),
                            ),
                    ),
            )
            .child(nav)
    }

    /// The header of the content pane: the page name, and the shortcut the
    /// launcher answers to on the right.
    fn render_header(&self, pal: &themes::Palette) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .h(px(38.0))
            .px_6()
            .bg(pal.surface)
            .border_b_1()
            .border_color(pal.line)
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pal.text_2)
                    .child(self.page.label()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(pal.muted)
                    .child(crate::hotkey::format_hotkey(&self.hotkey)),
            )
    }

    /// 通用: the two switches that change how the app behaves.
    fn page_general(&self, pal: &themes::Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let launch_enabled = crate::autostart::is_enabled();
        let entity = cx.entity();
        let launch_row = setting_row(
            pal,
            "登录时自动启动",
            "通过用户 LaunchAgent 实现；移动应用位置后需重新开启",
            industrial_switch(
                "launch-at-login",
                launch_enabled,
                pal,
                move |checked, _window, cx| {
                    let result = crate::autostart::set_enabled(checked);
                    entity.update(cx, |_, cx| {
                        if let Err(e) = result {
                            eprintln!("[autostart] failed: {e:#}");
                        }
                        cx.notify();
                    });
                },
            ),
        );

        let config = crate::config::Config::load();
        let entity = cx.entity();
        let ime_row = setting_row(
            pal,
            "输入法支持",
            "打开后唤起会临时取得前台，系统输入法（中文/日文等）才能在输入框组字；关闭则不占用前台（启动器本来就在前台时会把键盘交还给上一个应用），中文输入法无法在启动器里组字；下次唤起生效",
            industrial_switch(
                "ime-toggle",
                config.ime,
                pal,
                move |checked, _window, cx| {
                    let result = crate::config::modify(|config| {
                        config.ime = checked;
                    });
                    entity.update(cx, |_, cx| {
                        if let Err(e) = result {
                            eprintln!("[settings] failed to save ime: {e}");
                        }
                        cx.notify();
                    });
                },
            ),
        );

        let apps_only = config.apps_only;
        let entity = cx.entity();
        let apps_only_row = setting_row(
            pal,
            "仅搜索应用程序",
            "只索引 Application 文件夹内的应用，排除系统深处的 helper；下次唤起生效",
            industrial_switch(
                "apps-only-toggle",
                apps_only,
                pal,
                move |checked, _window, cx| {
                    let result = crate::config::modify(|config| {
                        config.apps_only = checked;
                    });
                    entity.update(cx, |_, cx| {
                        if let Err(e) = result {
                            eprintln!("[settings] failed to save apps_only: {e}");
                        }
                        cx.notify();
                    });
                },
            ),
        );

        vec![
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_title("启动与索引".to_string(), pal))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(launch_row)
                        .child(apps_only_row),
                )
                .into_any_element(),
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_title("输入".to_string(), pal))
                .child(ime_row)
                .into_any_element(),
        ]
    }

    /// 快捷键: record a new global shortcut.
    fn page_hotkey(&self, pal: &themes::Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hotkey_display = crate::hotkey::format_hotkey(&self.hotkey);
        let recording = self.recording;
        let current = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .h(px(30.0))
            .px_3()
            .border_1()
            .border_color(if recording { pal.text } else { pal.line })
            .bg(pal.surface_muted)
            .font_family("Menlo")
            .text_size(px(12.0))
            .text_color(pal.text)
            .child(if recording {
                "录制中…".to_string()
            } else {
                hotkey_display
            });

        let row = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_3()
            .py_3()
            .border_b_1()
            .border_color(pal.line_muted)
            .child(current)
            .child(
                Button::new("record")
                    .label(if recording {
                        "取消"
                    } else {
                        "修改快捷键"
                    })
                    .when(recording, |button| button.primary())
                    .when(!recording, |button| button.outline())
                    .hover(move |style| {
                        let foreground = if recording { pal.on_primary } else { pal.text };
                        let border = if recording {
                            pal.primary_hover
                        } else {
                            pal.text_2
                        };
                        style.text_color(foreground).border_color(border)
                    })
                    .on_click(cx.listener(Self::start_recording)),
            );

        vec![
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_title("启动器快捷键".to_string(), pal))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(row)
                        .children(self.saved_at.as_ref().map(|msg| {
                            status_line(msg.clone(), feedback_color(msg, pal))
                        }))
                        .children(
                            crate::hotkey_error(cx).map(|msg| status_line(msg, pal.danger)),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(pal.muted)
                                .child("至少一个 ⌘/⌥/⌃ 修饰键；⇧ 单独使用会拦截普通大写输入。若与其他应用冲突，注册失败会显示在上面并恢复原快捷键"),
                        ),
                )
                .into_any_element(),
        ]
    }

    /// 搜索: how the launcher matches and how much habit counts.
    fn page_search(&self, pal: &themes::Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tuning = self.tuning;
        let knobs = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_0()
            .child(
                div()
                    .pb_3()
                    .text_size(px(12.0))
                    .text_color(pal.muted)
                    .child("单位与打分一致：1000 = 满分（词首或连续匹配）。拖动即时生效，下次输入即按新参数排序"),
            )
            .child(self.render_knob(
                "单字符查询阈值",
                "1 个字符要多高分才列出；1000 表示只有完全一致的词首",
                tuning.threshold_1,
                &self.sliders.threshold_1,
                pal,
            ))
            .child(self.render_knob(
                "双字符阈值",
                "2 个字符的查询门槛，默认允许缩写",
                tuning.threshold_2,
                &self.sliders.threshold_2,
                pal,
            ))
            .child(self.render_knob(
                "三字符及以上阈值",
                "长查询的门槛，默认容忍一处错拼或换位",
                tuning.threshold_3,
                &self.sliders.threshold_3,
                pal,
            ))
            .child(self.render_knob(
                "中段命中权重",
                "命中词中（非词首、非连续）时的得分，调低会让前缀/缩写更占优",
                tuning.match_mid,
                &self.sliders.match_mid,
                pal,
            ))
            .child(self.render_knob(
                "换位罚分（每对）",
                "相邻两个字母打反的代价；调小则错拼更容易命中",
                tuning.pen_transpose,
                &self.sliders.pen_transpose,
                pal,
            ))
            .child(self.render_knob(
                "bundle 名称权重",
                "用原始 bundle 名命中时的折扣，低于显示名",
                tuning.bundle_weight,
                &self.sliders.bundle_weight,
                pal,
            ))
            .child(self.render_knob(
                "习惯加成上限",
                "使用次数与最近使用最多能加分多少；0 表示完全按文本相似度排序",
                tuning.usage_boost_max,
                &self.sliders.usage_boost_max,
                pal,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("tuning-reset")
                            .label("恢复默认")
                            .outline()
                            .hover(|style| {
                                style.text_color(pal.text).border_color(pal.text_2)
                            })
                            .on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                                view.reset_tuning(window, cx);
                            })),
                    )
                    .children(self.tuning_saved_at.as_ref().map(|msg| {
                        status_line(msg.clone(), feedback_color(msg, pal))
                    })),
            );

        vec![
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_title("排序与容错".to_string(), pal))
                .child(knobs)
                .into_any_element(),
        ]
    }

    /// 使用记录: what the habit ranking knows, and how to forget it.
    fn page_usage(&self, pal: &themes::Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows = self.usage_rows(cx);
        let count = crate::usage_store(cx).count();

        let mut list = div().flex_shrink_0().flex().flex_col();
        if rows.is_empty() {
            list = list.child(
                div()
                    .py_8()
                    .border_b_1()
                    .border_color(pal.line_muted)
                    .text_size(px(13.0))
                    .text_color(pal.muted)
                    .child("还没有记录，从启动器打开应用后就会出现"),
            );
        } else {
            for row in &rows {
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_3()
                        .py_3()
                        .overflow_hidden()
                        .border_b_1()
                        .border_color(pal.line_muted)
                        .child(
                            div().flex_1().min_w(px(0.)).overflow_hidden().child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .whitespace_nowrap()
                                    .truncate()
                                    .text_color(pal.text)
                                    .child(row.display.clone()),
                            ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .font_family("Menlo")
                                .whitespace_nowrap()
                                .text_color(pal.muted)
                                .child(format!("{} 次 · {}", row.count, row.age)),
                        ),
                );
            }
        }

        vec![
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_title("使用记录".to_string(), pal))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(pal.muted)
                        .child(format!("共 {count} 条记录。启动器按习惯排序：用得越多、越近，越靠前；相似度差距较大时仍以文本匹配为准")),
                )
                .child(list)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                        Button::new("usage-clear")
                            .label("清除使用记录")
                            .outline()
                            .text_color(pal.danger)
                            .hover(|style| {
                                style.text_color(pal.danger).border_color(pal.danger)
                            })
                            .on_click(cx.listener(|_view, _: &ClickEvent, _window, cx| {
                                match crate::usage_store(cx).clear() {
                                    Ok(()) => {}
                                    Err(e) => {
                                        eprintln!("[settings] failed to clear usage: {e}")
                                    }
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            div()
                                .flex_shrink()
                                .text_size(px(11.0))
                                .font_family("Menlo")
                                .text_color(pal.muted)
                                .truncate()
                                .child("~/Library/Application Support/touchery/usage.json"),
                        ),
                )
                .into_any_element(),
        ]
    }

    /// 主题: pick one of the Lua themes.
    fn page_themes(&self, pal: &themes::Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let active_stem = cx.global::<crate::themes::ThemeState>().active_stem.clone();
        let user_themes = cx.global::<crate::themes::ThemeState>().user_themes.clone();

        let mut list = div().flex_shrink_0().flex().flex_col().gap_2();
        list = list.child(self.render_theme_row(
            "builtin",
            "Industrial Desktop（随系统深浅色）",
            active_stem.is_none(),
            pal,
            None,
            cx,
        ));
        for theme in &user_themes {
            list = list.child(self.render_theme_row(
                &theme.stem,
                theme.display_name(),
                active_stem.as_deref() == Some(theme.stem.as_str()),
                pal,
                Some(theme.stem.clone()),
                cx,
            ));
        }

        vec![
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_title("主题".to_string(), pal))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div().text_size(px(12.0)).text_color(pal.muted).child(
                                "默认主题严格使用黑白灰；放置自定义 .lua 主题后可在此切换。",
                            ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_family("Menlo")
                                .text_color(pal.muted)
                                .child("~/Library/Application Support/touchery/themes"),
                        ),
                )
                .child(list)
                .into_any_element(),
        ]
    }

    /// One parked plugin: what it is, where it sits and why it is not loaded.
    fn render_legacy_row(
        &self,
        plugin: &LegacyRowView,
        pal: &crate::themes::Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let file_name = plugin.file_name.clone();
        let title = match &plugin.version {
            Some(version) => format!("{} {version}", plugin.name),
            None => plugin.name.clone(),
        };
        let details = match &plugin.range {
            Some(range) => format!("需要 Touchery {range} · {}", plugin.reason),
            None => plugin.reason.clone(),
        };

        let reveal_name = file_name.clone();
        let armed = self.pending_delete.as_deref() == Some(file_name.as_str());
        let delete_name = file_name.clone();

        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_3()
            .py_3()
            .overflow_hidden()
            .border_b_1()
            .border_color(pal.line_muted)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_y_0p5()
                    .overflow_hidden()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .truncate()
                            .text_color(pal.text)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_family("Menlo")
                            .whitespace_nowrap()
                            .truncate()
                            .text_color(pal.muted)
                            .child(file_name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .whitespace_nowrap()
                            .truncate()
                            .text_color(pal.danger)
                            .child(details),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("legacy-reveal-{file_name}")))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(pal.link)
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(move |_, _, cx: &mut App| {
                        let name = reveal_name.clone();
                        cx.background_executor()
                            .spawn(async move {
                                if let Some(dir) = crate::plugins::plugins_dir() {
                                    let _ = std::process::Command::new("open")
                                        .arg("-R")
                                        .arg(dir.join(name))
                                        .status();
                                }
                            })
                            .detach();
                    })
                    .child("显示"),
            )
            .child(
                Button::new(SharedString::from(format!("legacy-delete-{file_name}")))
                    .label(if armed { "确认删除" } else { "删除" })
                    .compact()
                    .when(armed, |button| button.outline())
                    .when(!armed, |button| button.ghost())
                    .text_color(pal.danger)
                    .hover(|style| {
                        let style = style.text_color(pal.danger);
                        if armed {
                            style.border_color(pal.danger)
                        } else {
                            style.bg(pal.hover)
                        }
                    })
                    .on_click(cx.listener(move |view, _: &ClickEvent, _window, cx| {
                        view.request_delete(&delete_name, cx);
                    })),
            )
    }

    /// 插件: what is loaded and what each plugin is doing.
    fn page_plugins(&self, pal: &themes::Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let plugins = self.plugin_rows.clone();
        let legacy = self.legacy_rows.clone();
        let mut list = div().flex_shrink_0().flex().flex_col();
        if plugins.is_empty() {
            list = list.child(
                div()
                    .py_8()
                    .border_b_1()
                    .border_color(pal.line_muted)
                    .text_size(px(13.0))
                    .text_color(pal.muted)
                    .child("暂无插件，将 .lua 文件放入上述目录后重启应用"),
            );
        } else {
            for plugin in &plugins {
                list = list.child(self.render_plugin_row(plugin, pal, cx));
            }
        }

        let mut rows: Vec<AnyElement> = vec![
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_title("插件".to_string(), pal))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(pal.muted)
                                .child(format!(
                                    "共 {} 个插件。选择 .lua 文件安装，安装后立即生效。",
                                    plugins.len()
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_family("Menlo")
                                .text_color(pal.muted)
                                .child("~/Library/Application Support/touchery/plugins"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            Button::new("plugin-install")
                                .label("安装插件…")
                                .outline()
                                .hover(|style| style.text_color(pal.text).border_color(pal.text_2))
                                .on_click(cx.listener(|view, _: &ClickEvent, _window, cx| {
                                    view.install_plugin_from_picker(cx);
                                })),
                        )
                        .children(self.install_status_shown.as_ref().map(|status| {
                            status_line(
                                status.message.clone(),
                                if status.failed { pal.danger } else { pal.ok },
                            )
                        })),
                )
                .child(list)
                .into_any_element(),
        ];

        if !legacy.is_empty() {
            let mut section = div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_4()
                .child(section_title("不兼容的插件".to_string(), pal))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(pal.muted)
                        .child(format!(
                            "{} 个插件已移入 legacy/，建议删除。它们声明的 Touchery 版本区间不包含当前版本 {}，因此不会被加载；区间重新匹配时会自动移回原位置。",
                            legacy.len(),
                            crate::plugins::APP_VERSION
                        )),
                );
            for plugin in &legacy {
                section = section.child(self.render_legacy_row(plugin, pal, cx));
            }
            rows.push(section.into_any_element());
        }

        rows
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = themes::palette(cx);
        self.refresh_plugin_rows(cx);

        let rows = match self.page {
            SettingsPage::General => self.page_general(&pal, cx),
            SettingsPage::Hotkey => self.page_hotkey(&pal, cx),
            SettingsPage::Search => self.page_search(&pal, cx),
            SettingsPage::Usage => self.page_usage(&pal, cx),
            SettingsPage::Themes => self.page_themes(&pal, cx),
            SettingsPage::Plugins => self.page_plugins(&pal, cx),
        };

        div()
            .id("settings-root")
            .size_full()
            .w_full()
            .flex()
            .bg(pal.bg)
            .child(self.render_sidebar(&pal, cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_header(&pal))
                    .child(
                        div()
                            .id("settings-content")
                            .flex_1()
                            .min_h(px(0.))
                            .px(px(32.0))
                            .pt(px(28.0))
                            .pb(px(40.0))
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(1080.0))
                                    .flex()
                                    .flex_col()
                                    .gap_8()
                                    .children(rows),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::humanize_age;

    #[test]
    fn ages_are_worded_for_people() {
        assert_eq!(humanize_age(0), "刚刚");
        assert_eq!(humanize_age(59), "刚刚");
        assert_eq!(humanize_age(60), "1 分钟前");
        assert_eq!(humanize_age(3599), "59 分钟前");
        assert_eq!(humanize_age(3600), "1 小时前");
        assert_eq!(humanize_age(86_399), "23 小时前");
        assert_eq!(humanize_age(86_400), "1 天前");
        assert_eq!(humanize_age(2_591_999), "29 天前");
        assert_eq!(humanize_age(2_592_000), "1 个月前");
        // A clock that jumped backwards reads as "just now", never negative.
        assert_eq!(humanize_age(-500), "刚刚");
    }
}
