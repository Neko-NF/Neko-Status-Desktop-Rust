#![cfg_attr(windows, windows_subsystem = "windows")]
//! GPUI only owns the visible surface. The Windows resident owns live samples.
mod accessibility;
mod account;
mod account_view;
mod automatic;
mod avatar;
mod background;
mod chart;
mod conflict;
mod connection;
mod design;
mod desktop_guard;
mod device;
mod external_link;
mod health;
mod import_view;
mod lab_view;
mod local_file;
mod migration;
#[path = "../../src/monitor.rs"]
mod monitor;
mod motion;
mod network_info;
#[cfg(windows)]
mod notice_view;
#[cfg(all(test, not(windows)))]
#[path = "resident/notifications.rs"]
mod notifications;
mod overview;
mod pairing;
mod palette;
mod picture;
mod placement;
#[cfg(any(windows, test))]
mod power_status;
mod preferences;
mod privacy;
mod privacy_view;
mod protocol;
#[cfg(windows)]
mod resident;
#[cfg(windows)]
#[path = "../../src/win/sensors.rs"]
mod sensors;
#[cfg(windows)]
mod session;
mod settings;
mod sharing;
mod shortcuts;
#[cfg(any(windows, test))]
mod startup;
mod system_accent;
#[cfg(windows)]
mod system_link;
mod system_view;
mod update;
mod update_view;
mod vault;
mod welcome;

use design::*;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    component::{Theme as KitTheme, ThemeMode},
    prelude::*,
    *,
};
use monitor::{History, Metric};
use palette::{Accent, Ink, PRESETS, Scheme};
use preferences::{Layout, Mode, Preferences, Reopen};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const TOP_BAR: f32 = 68.;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Privacy,
    Settings,
    Notices,
    Account,
    System,
    Health,
    Updates,
    Shortcuts,
}

#[derive(Clone, Copy, PartialEq)]
enum Intent {
    Home,
    QuickStart,
    SkipSetup,
    SetupServer,
    SetupImport,
    Privacy,
    Settings,
    Notices,
    ToggleTheme,
    Details,
    RecoverSettings,
    RetryPreferences,
    AppearanceTab,
    ReportingTab,
    BackgroundTab,
    BackupsTab,
    SystemInfo,
    UpdateCenter,
    VersionMaintenance,
    PrepareUpgrade,
    PrepareRollback,
    FindArchive,
    PrepareUninstall,
    MaintenanceBackups,
    MaintenanceCleanup,
    MaintenanceLogin,
    MaintenanceReporting,
    MaintenancePairing,
    MaintenanceAccount,
    InstalledApps,
    KeyboardHelp,
    #[cfg(windows)]
    EnablePauseKey,
    #[cfg(windows)]
    DisablePauseKey,
    ShortcutHome,
    ShortcutPrivacy,
    ShortcutAccount,
    ShortcutNotices,
    ShortcutSettings,
    ThirdParty,
    IconLicense,
    ProjectHome,
    ReleaseNotes,
    FindLicense,
    CheckUpdate,
    VerifyApp,
    DownloadUpdate,
    LocateUpdate,
    StopUpdate,
    AutoUpdates,
    DisableAutoUpdates,
    CancelAutoCheck,
    Minute,
    Five,
    Back,
    Sidebar,
    Split,
    Workbench,
    Start,
    Cancel,
    Confirm,
    Auto,
    Light,
    Dark,
    Scheduled,
    ApplyNight,
    ScaleDown,
    ScaleUp,
    ScaleReset,
    FontReset,
    Blue,
    Iris,
    Graphite,
    Lavender,
    Apricot,
    Sakura,
    Ocean,
    WindowsAccent,
    Apply,
    Reset,
    EditRules,
    PickApps,
    PickPresets,
    PickProgram,
    CancelPicker,
    AddSelected,
    PrevApps,
    NextApps,
    PrevRules,
    NextRules,
    AddRule,
    DropRule,
    SaveRules,
    CloseRules,
    ReviewShare,
    ReviewStartup,
    SaveStartup,
    CancelStartup,
    ForgetStartup,
    ReloadAutomatic,
    AllowBase,
    AllowApp,
    AllowTitle,
    AllowScreen,
    RetryNow,
    HistoryToggle,
    WithdrawApp,
    WithdrawTitle,
    WithdrawScreen,
    StartShare,
    Pause,
    Timed15,
    Timed30,
    Timed60,
    UntilStop,
    KeyMethod,
    RegisterMethod,
    SubmitRegistration,
    LoginExisting,
    ChooseName,
    RetryPair,
    LoginMethod,
    TestServer,
    StopTest,
    Continue,
    Verify,
    AcceptDevice,
    CancelDevice,
    CancelRestore,
    RetryRestore,
    ForgetDevice,
    RemoveDevice,
    EditSite,
    ServerList,
    AddServer,
    ReviewServer,
    RemoveServer,
    ConfirmServerRemoval,
    SaveServer,
    Editor,
    Notes,
    Untitled,
    UnknownApp,
    NormalTrial,
    LockedTrial,
    RetryTrial,
    Every5,
    Every10,
    Every15,
    Every30,
    Every60,
    Every120,
    Every300,
    ApplyPeriod,
    ScreenshotAuto,
    ScreenshotTimed,
    Screenshot10,
    Screenshot30,
    Screenshot60,
    Screenshot300,
    ScreenshotSeconds,
    ScreenshotMinutes,
    ScreenshotHours,
    ApplyScreenshot,
    OpenPicture,
    PictureLater,
    PictureKey,
    CancelPicture,
    SendPicture,
    ConfirmPicture,
    BackToPicture,
    ZoomPicture,
    AccountPage,
    ResumeAccount,
    CheckAccount,
    EnterServer,
    AccountLogin,
    AccountRegister,
    AccountAddress,
    SubmitAccount,
    RefreshProfile,
    ReviewAlerts,
    BeginAlerts,
    StopAlerts,
    RevokeAlerts,
    CancelAlerts,
    #[cfg(windows)]
    OpenRecentActivity,
    PairFromAccount,
    OpenFollows,
    RefreshFollows,
    PreviousFollows,
    NextFollows,
    ListFollowers,
    ListBlocked,
    RefreshPeople,
    BlockPerson,
    BlockSlot1,
    BlockSlot2,
    BlockSlot3,
    BlockSlot4,
    BlockSlot5,
    FindUser,
    FindByName,
    FindByUid,
    SubmitUserSearch,
    SelectPerson1,
    SelectPerson2,
    SelectPerson3,
    SelectPerson4,
    SelectPerson5,
    ShowFollowApps,
    StopFollowing,
    ToggleAppReminder,
    RemoveAppReminder,
    SaveFollowChange,
    CancelFollowChange,
    EditProfile,
    UseServerValue,
    KeepDraftValue,
    EditAvatar,
    ChooseAvatar,
    RotateAvatar,
    ResetAvatar,
    ZoomInAvatar,
    ZoomOutAvatar,
    ApplyAvatar,
    AdjustAvatar,
    RemoveAvatar,
    RenewLogin,
    ChangePassword,
    SignOut,
    RemoveLogin,
    ConfirmAccount,
    CancelAccount,
    LocalBackups,
    StoreOne,
    StoreTwo,
    RecallOne,
    RecallTwo,
    EraseOne,
    EraseTwo,
    BackupBack,
    ConfirmBackup,
    OpenCleanup,
    CleanOrdinary,
    CleanHistory,
    CleanUpdates,
    CleanNotices,
    PreviewCleanup,
    EditCleanup,
    ConfirmCleanup,
    PreviewSettings,
    ChooseSource,
    CancelImport,
    CommitImport,
    AskOnClose,
    TrayOnClose,
    ExitOnClose,
    CancelClose,
    KeepRunning,
    QuitNow,
    #[cfg(windows)]
    EnableStartup,
    #[cfg(windows)]
    WindowStartup,
    #[cfg(windows)]
    DisableStartup,
    #[cfg(windows)]
    RefreshStartup,
    #[cfg(windows)]
    SystemStartup,
    #[cfg(windows)]
    ManageNotices,
    #[cfg(windows)]
    WindowsNotifications,
    #[cfg(windows)]
    RetryNotices,
    #[cfg(windows)]
    ResumeNotices,
    ServiceHealth,
    RefreshHealth,
    CopyHealth,
    HealthSettings,
    HealthPrivacy,
    Forget,
}
use Intent::*;

#[derive(Default)]
struct ClickGuard {
    last_click: Option<(Instant, Point<Pixels>)>,
}
impl ClickGuard {
    // A second press must not land on the setting revealed by the first.
    // Only protect the previous hit position, never keyboard navigation.
    pub fn protect(&mut self, event: &gpui::ClickEvent) {
        self.last_click = (!event.is_keyboard()).then(|| (Instant::now(), event.position()));
    }

    pub fn repeated(&mut self, event: &gpui::MouseDownEvent) -> bool {
        if event.button != gpui::MouseButton::Left {
            return false;
        }
        let Some((at, pos)) = self.last_click.take() else {
            return false;
        };
        if (at.elapsed() < Duration::from_millis(600) || event.click_count > 1)
            && (pos.x - event.position.x).as_f32().abs() <= 8.
            && (pos.y - event.position.y).as_f32().abs() <= 8.
        {
            self.last_click = Some((Instant::now(), pos));
            return true;
        }
        false
    }
}

struct Desktop {
    clicks: ClickGuard,
    offer_pending: bool,
    opening: settings::loading::Opening,
    welcome: bool,
    health: health::Panel,
    user: account_view::Panel,
    picture: picture::Panel,
    automatic: automatic::Panel,
    device_info: system_view::Panel,
    updates: update_view::Panel,
    startup_updates: update_view::Startup,
    maintenance: Option<update_view::Maintenance>,
    scheme: Scheme,
    system_contrast: bool,
    prefs: Preferences,
    fonts: settings::font::Fonts,
    ink: Ink,
    field: Entity<InputState>,
    invalid: bool,
    persist: bool,
    save_failed: bool,
    preference_task: Option<Task<()>>,
    slow_preferences: bool,
    recovering: Option<Task<()>>,
    #[cfg(windows)]
    notice_link: external_link::Handoff,
    save_notice: Option<&'static str>,
    save_result: Option<bool>,
    pending_page: Option<Reopen>,
    page: Page,
    history: History,
    tray: bool,
    ask_close: bool,
    #[cfg(windows)]
    startup: Option<startup::Registration>,
    #[cfg(windows)]
    startup_error: Option<&'static str>,
    #[cfg(windows)]
    startup_request: Option<background::StartupRequest>,
    fixed: Option<u64>,
    minutes: u8,
    interval: u32,
    seconds: Entity<InputState>,
    period_error: Option<&'static str>,
    image_time: settings::screenshot::TimingInput,
    time_fields: [Entity<InputState>; 2],
    invalid_night: bool,
    profile: preferences::Profile,
    transfer: import_view::Transfer,

    hovered: bool,
    bell: motion::Bell,
    retry_motion: Option<Instant>,
    history_open: bool,
    shortcut_down: bool,
    shortcut_release: Option<Instant>,
    settings_section: settings::Section,
    shortcut_origin: (Page, usize),
    art: [Arc<Image>; 4],
    keys: [FocusHandle; Forget as usize + 1],
    host: device::Host,
    connect: connection::Form,
    trial: privacy_view::Trial,
    lab: pairing::Lab,
    rehearse: bool,
    wait: Option<Task<()>>,
    candidate_seen: Option<Instant>,
    return_focus: Intent,
}

fn flag(name: &str) -> bool {
    std::env::args_os().any(|a| a == name)
}

fn initial_prefs(mut prefs: Preferences) -> Preferences {
    if flag("--dark") {
        prefs.mode = Mode::Dark;
    }
    if flag("--light") {
        prefs.mode = Mode::Light;
    }
    if flag("--still") {
        prefs.still = true;
    }
    if flag("--contrast") {
        prefs.contrast = true;
    }
    if let Some(n) = std::env::args_os()
        .find_map(|a| a.to_str()?.strip_prefix("--accent=")?.parse::<usize>().ok())
        .filter(|&n| n < PRESETS.len())
    {
        prefs.accent = Accent::Preset(n);
    }
    prefs
}

impl Desktop {
    fn new(
        demo: bool,
        host: device::Host,
        mut history: History,
        tray: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        placement::track(window, cx, !demo);
        let fixed = demo.then(|| history.demo(flag("--stale"), flag("--failed")));
        let keys = std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        let (page, focus) = if demo && flag("--demo") && flag("--demo-privacy") {
            (Page::Privacy, Privacy)
        } else if demo && flag("--demo") && flag("--demo-system") {
            (Page::System, Back)
        } else if demo && flag("--demo") && flag("--demo-settings") {
            (Page::Settings, Settings)
        } else {
            (Page::Overview, Home)
        };
        // A partly visible focus ring can leave the top of the preview
        // clipped. Reveal the whole target for keyboard-only review.
        for id in [
            OpenPicture,
            CancelPicture,
            ZoomPicture,
            SendPicture,
            BackToPicture,
            ConfirmPicture,
        ] {
            cx.on_focus(&keys[id as usize], window, move |s, w, cx| {
                if let Some(scroll) = s.picture.review_scroll() {
                    if id == OpenPicture {
                        scroll.set_offset(Default::default());
                    } else if w.last_input_was_keyboard() {
                        // Moving a button on mouse-down would lose the click.
                        scroll.scroll_to_bottom();
                    }
                    cx.notify();
                }
            })
            .detach();
        }
        keys[focus as usize].focus(window, cx);
        let persist = std::env::var_os("NEKO_NEXT_HOME").is_none()
            && !flag("--demo")
            && !flag("--pair-lab")
            && (cfg!(windows)
                || (cfg!(target_os = "linux") && std::env::var_os("XDG_STATE_HOME").is_some()));
        let profile = if persist {
            preferences::Profile::for_window(host.borrow().revisions.clone())
        } else {
            preferences::Profile::default()
        };
        #[cfg(windows)]
        if persist {
            notice_view::sync(&profile);
        }
        let mut prefs = initial_prefs(profile.prefs);
        let forced = system_accent::contrast(None);
        let scheme = if forced.is_some() {
            Scheme::Contrast
        } else {
            prefs.resolve(window.appearance())
        };
        let ink = forced.unwrap_or_else(|| scheme.ink(prefs.accent));
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("#RRGGBB")
                .default_value(prefs.color_input())
                .validate(|s, _| {
                    s.len() <= 7 && s.chars().all(|v| v.is_ascii_hexdigit() || v == '#')
                })
        });
        let seconds = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("5–3600")
                .default_value(profile.interval.to_string())
        });
        let image_time =
            settings::screenshot::TimingInput::new(prefs.screenshot.seconds, window, cx);
        let time_fields = [prefs.night.start, prefs.night.end].map(|m| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("HH:MM")
                    .default_value(format!("{:02}:{:02}", m / 60, m % 60))
            })
        });
        for (input, action) in [
            (&seconds, ApplyPeriod),
            (&image_time.field, ApplyScreenshot),
            (&field, Apply),
            (&time_fields[0], ApplyNight),
            (&time_fields[1], ApplyNight),
        ] {
            cx.subscribe_in(
                input,
                window,
                move |s, _, evt: &gpui_kit::component::input::InputEvent, w, cx| {
                    use gpui_kit::component::input::InputEvent;
                    if s.page != Page::Settings
                        || s.transfer.busy()
                        || s.ask_close
                        || s.automatic.editing()
                    {
                        return;
                    }
                    if matches!(evt, InputEvent::Change) {
                        let clear = match action {
                            ApplyScreenshot => s.image_time.error.take(),
                            ApplyPeriod => s.period_error.take(),
                            _ => None,
                        };
                        if clear.is_some() {
                            cx.notify()
                        }
                    }
                    if matches!(evt, InputEvent::PressEnter { .. }) {
                        if action == ApplyScreenshot {
                            s.change_screenshot_timing(action, w, cx);
                        } else if action == ApplyPeriod {
                            s.change_interval(action, w, cx);
                        } else {
                            s.change_settings(action, w, cx);
                            cx.notify();
                        }
                    }
                },
            )
            .detach();
        }
        cx.observe_window_appearance(window, |s, w, cx| {
            s.refresh_theme(w, cx, false);
        })
        .detach();
        if !persist && flag("--sidebar") {
            prefs.layout = Layout::Sidebar;
        } else if !persist && flag("--workbench") {
            prefs.layout = Layout::Workbench;
        }
        if persist {
            let quitting = cx.on_app_quit(|s, cx| {
                s.submit_page();
                let revisions = s.host.borrow().revisions.clone();
                let executor = cx.background_executor().clone();
                async move {
                    for _ in 0..15 {
                        if !revisions.writing_preferences() {
                            break;
                        }
                        executor.timer(Duration::from_millis(10)).await;
                    }
                }
            });
            cx.on_release(move |s, _| {
                drop(quitting);
                s.host.borrow_mut().skip_launch();
                s.submit_page();
            })
            .detach();
        }
        cx.observe_window_visibility(window, |s, v, w, cx| {
            s.sync_system(w, v.is_visible(), cx);
            if !v.is_visible() {
                s.on_blur(w, cx);
            }
        })
        .detach();
        cx.observe_window_activation(window, |s, w, cx| {
            if w.is_window_active() && s.user.hidden() {
                s.restore_account_focus(w, cx);
            }
            #[cfg(windows)]
            if w.is_window_active() && s.page == Page::Settings && !s.ask_close {
                s.refresh_startup(w, cx);
                cx.notify();
            }
            if !w.is_window_active() {
                s.shortcut_down = false;
                s.shortcut_release = None;
                s.on_blur(w, cx);
            } else {
                s.sync_accessibility(w, cx);
            }
        })
        .detach();
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            weak.upgrade()
                .is_none_or(|view| view.update(cx, |s, cx| s.should_close(w, cx)))
        });
        let mut app = Self {
            clicks: ClickGuard::default(),
            offer_pending: false,
            opening: Default::default(),
            welcome: false,
            health: Default::default(),
            user: Default::default(),
            picture: Default::default(),
            automatic: Default::default(),
            device_info: Default::default(),
            updates: Default::default(),
            startup_updates: Default::default(),
            maintenance: None,
            host,
            connect: Default::default(),
            trial: Default::default(),
            rehearse: flag("--pair-lab"),
            lab: Default::default(),
            wait: None,
            candidate_seen: None,
            prefs,
            fonts: Default::default(),
            ink,
            persist,
            field,
            invalid: false,
            save_failed: profile.missed_page(),
            preference_task: None,
            slow_preferences: false,
            recovering: None,
            #[cfg(windows)]
            notice_link: Default::default(),
            save_notice: None,
            save_result: None,
            scheme,
            system_contrast: forced.is_some(),
            pending_page: None,
            page,
            history,
            tray,
            ask_close: false,
            #[cfg(windows)]
            startup: None,
            #[cfg(windows)]
            startup_error: None,
            #[cfg(windows)]
            startup_request: None,
            fixed,
            minutes: 5,
            interval: profile.interval,
            seconds,
            period_error: None,
            image_time,
            invalid_night: false,
            time_fields,
            profile,
            transfer: Default::default(),

            hovered: false,
            bell: Default::default(),
            retry_motion: None,
            history_open: false,
            shortcut_down: false,
            shortcut_release: None,
            settings_section: Default::default(),
            shortcut_origin: (Page::Overview, Home as usize),
            art: std::array::from_fn(|i| window_art(i % 2 != 0, i >= 2)),
            keys,
            return_focus: Home,
        };
        app.sync_font(window, cx);
        app.apply(window, cx);
        if persist {
            app.open_settings_file(true, window, cx);
        } else if app.host.borrow().state() == device::State::Reading {
            app.watch_restore(window, cx);
        } else {
            app.finish_restore(true, None, window, cx);
        }
        if app.host.borrow().snapshot().active {
            Self::observe_reports(window, cx);
        }
        app
    }

    // Refresh only a visible, authorized view. Scheduling does not depend on this task.
    fn observe_reports(w: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(w, async move |weak, cx| {
            let mut previous = None;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                if !weak
                    .update_in(cx, |s, w, cx| {
                        let snapshot = s.host.borrow().snapshot();
                        let active = snapshot.active;
                        // A rejected grant can remove Pause before the first poll.
                        // Preserve keyboard access without taking focus from a form.
                        if !active && s.keys[Pause as usize].is_focused(w) {
                            let target = match s.page {
                                _ if s.ask_close => CancelClose,
                                Page::Overview => Home,
                                Page::Privacy => Privacy,
                                _ => Back,
                            };
                            s.keys[target as usize].focus(w, cx);
                        }
                        if previous.as_ref() != Some(&snapshot) {
                            previous = Some(snapshot);
                            cx.notify();
                        }
                        active
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn now(&self) -> u64 {
        #[cfg(windows)]
        {
            self.fixed.unwrap_or_else(sensors::now)
        }
        #[cfg(not(windows))]
        {
            self.fixed.unwrap_or_default()
        }
    }

    fn storage_unavailable(&self) -> bool {
        self.persist && !self.profile.available()
    }
    fn apply(&self, w: &mut Window, cx: &mut Context<Self>) {
        cx.set_reduce_motion(self.prefs.still || system_accent::reduce_motion());
        let p = self.ink;
        KitTheme::change(
            if self.ink.light_background() {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            Some(w),
            cx,
        );
        KitTheme::update(cx, |theme| {
            theme.font_family = self.fonts.active.family.clone();
            theme.primary = rgb(p.accent).into();
            theme.background = rgb(p.base).into();
            theme.foreground = rgb(p.text).into();
            theme.tokens.switch = Hsla::from(rgb(p.muted)).into();
            theme.tokens.switch_thumb = Hsla::from(rgb(p.on_accent)).into();
            theme.primary_foreground = rgb(p.on_accent).into();
            theme.muted_foreground = rgb(p.quiet).into();
            theme.input = rgb(p.muted).into();
            theme.border = rgb(p.line).into();
            theme.popover = rgb(p.surface_elevated).into();
            theme.popover_foreground = rgb(p.text).into();
            theme.selection = rgba((p.accent << 8) | 55).into();
            theme.danger = rgb(p.danger).into();
            theme.success = rgb(p.success).into();
            theme.warning = rgb(p.warning).into();
            theme.info = rgb(p.info).into();
            theme.ring = rgb(p.focus).into();
        });
    }
    fn restore_form_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Health && self.keys[TestServer as usize].is_focused(w) {
            self.keys[HealthPrivacy as usize].focus(w, cx);
        }
        self.dismiss_settings_edit(w, cx);
        if self.page == Page::Privacy
            && (self.automatic.busy() || self.connect.busy() || self.connect.testing())
        {
            // The focused control disappears below. Retain keyboard navigation
            // on return, without activating a hidden window.
            self.keys[Privacy as usize].focus(w, cx);
        }
        self.restore_account_focus(w, cx);
        self.restore_import_focus(w, cx);
    }

    fn on_blur(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.opening.interrupt();
        if self.keys[CancelAutoCheck as usize].is_focused(w) {
            self.keys[Home as usize].focus(w, cx);
        }
        self.startup_updates.cancel();
        #[cfg(windows)]
        self.notice_link.stop_handoff();
        if self.page == Page::Updates || self.updates.checking() {
            self.updates.cancel();
            cx.notify();
        }
        self.host.borrow_mut().cancel_unstarted();
        self.restore_form_focus(w, cx);
        self.picture_blur(w, cx);
        if !w.is_visible() || !self.hide_avatar_source(cx) {
            self.leave_forms(self.program_dialog(w), cx);
        }
    }

    fn act(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if self.page == Page::Notices && id != WindowsNotifications {
            self.notice_link.stop_handoff();
        }
        let id = match id {
            ToggleTheme if self.system_contrast => {
                self.settings_section = settings::Section::Appearance;
                Settings
            }
            other => other,
        };
        if !self.profile.saving() {
            self.save_notice = None;
            self.save_result = None;
        }
        self.host.borrow_mut().skip_launch();
        if self.opening.visible() && !self.ask_close {
            self.opening.interrupt();
            return self.opening_action(id, w, cx);
        }
        if matches!(
            id,
            AppearanceTab | ReportingTab | BackgroundTab | BackupsTab
        ) {
            return self.show_section(id, w, cx);
        }
        if !self.shortcut_allowed(id, w) {
            return;
        }
        if matches!(id, QuickStart | SkipSetup | SetupServer | SetupImport) && !self.can_welcome() {
            return;
        }
        let pause_during_save = matches!(self.page, Page::Updates | Page::Notices) && id == Pause;
        if self.dismiss_settings_edit(w, cx)
            && !pause_during_save
            && !matches!(id, Back | Home | Privacy | Settings | Notices | AccountPage)
        {
            return;
        }
        if self.automatic.busy() && !matches!(id, CancelStartup | SaveStartup | ForgetStartup) {
            self.cancel_automatic();
            if matches!(id, Back | Pause) {
                self.keys[Privacy as usize].focus(w, cx);
                cx.notify();
                return;
            }
            if !matches!(
                id,
                Home | Privacy | Settings | Notices | AccountPage | ToggleTheme
            ) {
                cx.notify();
                return;
            }
        }
        if self.picture.open() {
            if !matches!(
                id,
                Back | Home
                    | Privacy
                    | Settings
                    | Notices
                    | AccountPage
                    | Pause
                    | ToggleTheme
                    | CancelPicture
                    | SendPicture
                    | ConfirmPicture
                    | BackToPicture
                    | ZoomPicture
                    | PictureLater
                    | PictureKey
            ) {
                return;
            }
            if matches!(
                id,
                Back | Home | Privacy | Settings | Notices | AccountPage | Pause
            ) {
                self.clear_picture(w);
                if id == Back {
                    self.keys[Privacy as usize].focus(w, cx);
                    cx.notify();
                    return;
                }
            }
        }
        if matches!(
            id,
            EditRules | OpenPicture | ReviewShare | ReviewStartup | ForgetDevice | ServerList
        ) {
            self.connect.clear_test();
        }
        if id == UpdateCenter && !self.can_enter_updates() {
            return;
        }
        if self.page == Page::Overview
            && matches!(
                id,
                Settings | RecoverSettings | Privacy | Details | Notices | SystemInfo | AccountPage
            )
        {
            self.startup_updates.cancel();
        }
        if self.page == Page::Account
            && self.user.follows_open()
            && !self.ask_close
            && matches!(id, Back | CancelAccount)
        {
            return self.act(AccountPage, w, cx);
        }
        if id == Back && self.page == Page::Updates && !self.ask_close && self.updates.reading() {
            return self.leave_reader(w, cx);
        }
        if id == Back && self.page == Page::Shortcuts && !self.ask_close {
            return self.close_shortcuts(w, cx);
        }
        if self.maintenance_navigation(id, w, cx) {
            return;
        }
        if self.page == Page::Updates
            && !self.ask_close
            && matches!(
                id,
                Home | Privacy | Settings | Back | Notices | AccountPage | Pause
            )
        {
            self.updates = Default::default();
        }
        let mut focus = id;
        if matches!(
            id,
            Home | Back | Settings | RecoverSettings | Notices | AccountPage
        ) || (matches!(self.page, Page::Account | Page::Health)
            && matches!(id, Privacy | Details | Pause))
        {
            self.history_open = false;
            self.leave_lab(cx);
        }
        #[cfg(windows)]
        if self.page == Page::Settings
            && matches!(
                id,
                Privacy
                    | Details
                    | UpdateCenter
                    | ManageNotices
                    | QuickStart
                    | PreviewSettings
                    | LocalBackups
                    | OpenCleanup
                    | Pause
            )
        {
            self.stop_startup_edit();
        }
        if self.page == Page::Settings
            && !matches!(
                id,
                CommitImport
                    | CancelImport
                    | PreviewSettings
                    | ChooseSource
                    | KeyboardHelp
                    | LocalBackups
                    | StoreOne
                    | StoreTwo
                    | RecallOne
                    | RecallTwo
                    | EraseOne
                    | EraseTwo
                    | BackupBack
                    | ConfirmBackup
                    | OpenCleanup
                    | CleanOrdinary
                    | CleanHistory
                    | CleanUpdates
                    | CleanNotices
                    | PreviewCleanup
                    | EditCleanup
                    | ConfirmCleanup
            )
        {
            self.transfer.dismiss();
        }
        if self.ask_close && !matches!(id, CancelClose | KeepRunning | QuitNow | Pause) {
            return;
        }
        if matches!(
            id,
            Home | Privacy
                | Settings
                | RecoverSettings
                | Notices
                | AccountPage
                | Details
                | SystemInfo
        ) {
            self.offer_pending = false;
            self.welcome = false;
        }
        match id {
            #[cfg(windows)]
            EnablePauseKey | DisablePauseKey => {
                resident::pause_key::request(
                    id == EnablePauseKey,
                    desktop_guard::Foreground::read(w),
                );
                cx.notify();
                return;
            }
            KeyboardHelp => {
                self.open_shortcuts(Some(KeyboardHelp), w, cx);
                return;
            }
            ShortcutHome | ShortcutPrivacy | ShortcutAccount | ShortcutNotices
            | ShortcutSettings => {
                return self.shortcut_destination(id, w, cx);
            }
            QuickStart | SkipSetup | SetupServer | SetupImport => {
                return self.welcome_action(id, w, cx);
            }
            #[cfg(windows)]
            RetryNotices | ResumeNotices => return self.retry_notices(id, w, cx),
            #[cfg(windows)]
            WindowsNotifications => return self.open_notice_settings(w, cx),
            #[cfg(windows)]
            ManageNotices => {
                if self.page == Page::Settings && self.persist {
                    self.act(Notices, w, cx);
                    self.keys[Back as usize].focus(w, cx);
                }
                return;
            }
            ServiceHealth | RefreshHealth | CopyHealth | HealthSettings | HealthPrivacy => {
                return self.health_action(id, w, cx);
            }
            CancelRestore | RetryRestore => return self.restore_action(id, w, cx),
            CancelStartup | SaveStartup | ForgetStartup | ReloadAutomatic => {
                return self.automatic_action(id, w, cx);
            }
            OpenPicture | CancelPicture | SendPicture | ConfirmPicture | BackToPicture
            | ZoomPicture | PictureLater | PictureKey => return self.picture_action(id, w, cx),
            #[cfg(windows)]
            OpenRecentActivity => {
                if self.page == Page::Notices {
                    let tag = self.host.borrow().account.alert_tag();
                    if let Some(tag) = tag {
                        self.open_alert(tag, w, cx);
                    }
                }
                return;
            }
            AccountPage | ResumeAccount => return self.open_account(w, cx),
            TestServer | StopTest if self.page == Page::Account => {
                return self.account_action(id, w, cx);
            }
            CheckAccount | EnterServer | AccountLogin | AccountRegister | AccountAddress
            | ListFollowers | ListBlocked | RefreshPeople | BlockPerson | BlockSlot1
            | BlockSlot2 | BlockSlot3 | BlockSlot4 | BlockSlot5 | FindUser | FindByName
            | FindByUid | SubmitUserSearch | SelectPerson1 | SelectPerson2 | SelectPerson3
            | SelectPerson4 | SelectPerson5 | ShowFollowApps | StopFollowing
            | ToggleAppReminder | RemoveAppReminder | SaveFollowChange | CancelFollowChange
            | ReviewAlerts | BeginAlerts | StopAlerts | RevokeAlerts | CancelAlerts
            | PairFromAccount | OpenFollows | RefreshFollows | NextFollows | PreviousFollows
            | SubmitAccount | RefreshProfile | EditProfile | UseServerValue | KeepDraftValue
            | RenewLogin | ChangePassword | SignOut | RemoveLogin | ConfirmAccount
            | CancelAccount | EditAvatar | ChooseAvatar | RotateAvatar | ResetAvatar
            | ZoomInAvatar | ZoomOutAvatar | ApplyAvatar | AdjustAvatar | RemoveAvatar => {
                return self.account_action(id, w, cx);
            }
            CancelClose | KeepRunning | QuitNow => return self.close_choice(id, w, cx),
            AppearanceTab | ReportingTab | BackgroundTab | BackupsTab => return,
            RetryPreferences => {
                if self.page == Page::Settings
                    && self.save_failed
                    && !self.storage_unavailable()
                    && !self.transfer.busy()
                    && w.is_window_active()
                    && w.is_visible()
                {
                    self.save_preferences(cx);
                    self.keys[Settings as usize].focus(w, cx);
                }
                return;
            }
            AskOnClose | TrayOnClose | ExitOnClose => self.choose_close(id, cx),
            #[cfg(windows)]
            EnableStartup | WindowStartup | DisableStartup | RefreshStartup | SystemStartup => {
                return self.startup_action(id, w, cx);
            }
            PreviewSettings | ChooseSource | CancelImport | CommitImport | LocalBackups
            | StoreOne | StoreTwo | RecallOne | RecallTwo | EraseOne | EraseTwo | BackupBack
            | ConfirmBackup | OpenCleanup | CleanOrdinary | CleanHistory | CleanUpdates
            | CleanNotices | PreviewCleanup | EditCleanup | ConfirmCleanup => {
                return self.transfer_action(id, w, cx);
            }
            ScreenshotAuto | ScreenshotTimed | Screenshot10 | Screenshot30 | Screenshot60
            | Screenshot300 | ScreenshotSeconds | ScreenshotMinutes | ScreenshotHours
            | ApplyScreenshot => self.change_screenshot_timing(id, w, cx),
            Every5 | Every10 | Every15 | Every30 | Every60 | Every120 | Every300 | ApplyPeriod => {
                self.change_interval(id, w, cx)
            }
            NormalTrial => self.trial.condition = privacy::preview::Condition::Normal,
            LockedTrial => self.trial.condition = privacy::preview::Condition::Locked,
            RetryTrial => self.trial.condition = privacy::preview::Condition::Retry,
            HistoryToggle => self.history_open = !self.history_open,
            RetryNow | WithdrawApp | WithdrawTitle | WithdrawScreen => return,
            Pause => {
                self.host.borrow_mut().pause();
                self.connect = Default::default();
                focus = if self.ask_close {
                    CancelClose
                } else if self.page == Page::Privacy {
                    Privacy
                } else if self.maintaining() {
                    Back
                } else {
                    self.page = Page::Overview;
                    Details
                };
            }
            EditRules | PickApps | PickPresets | PickProgram | CancelPicker | AddSelected
            | PrevApps | NextApps | PrevRules | NextRules | AddRule | DropRule | SaveRules
            | CloseRules => {
                return self.rule_action(id, w, cx);
            }
            ReviewShare | ReviewStartup | AllowBase | AllowApp | AllowTitle | AllowScreen
            | StartShare | Timed15 | Timed30 | Timed60 | UntilStop | KeyMethod | LoginMethod
            | RegisterMethod | SubmitRegistration | LoginExisting | ChooseName | RetryPair
            | TestServer | StopTest | Continue | Verify | AcceptDevice | CancelDevice
            | ForgetDevice | RemoveDevice | EditSite | ServerList | AddServer | ReviewServer
            | RemoveServer | ConfirmServerRemoval | SaveServer => {
                return self.connection_action(id, w, cx);
            }
            Editor | Notes | Untitled | UnknownApp => {
                self.trial.scene = id as usize - Editor as usize
            }
            Start | Cancel | Confirm | Forget => return self.pair_action(id, w, cx),
            Home => self.page = Page::Overview,
            UpdateCenter => {
                self.use_startup_result();
                self.page = Page::Updates;
                focus = Back;
            }
            CancelAutoCheck => return self.cancel_startup_check(w, cx),
            VersionMaintenance | PrepareUpgrade | PrepareRollback | PrepareUninstall
            | FindArchive | MaintenanceBackups | MaintenanceCleanup | MaintenanceLogin
            | MaintenanceReporting | MaintenancePairing | MaintenanceAccount | InstalledApps => {
                return self.maintenance_action(id, w, cx);
            }
            VerifyApp | CheckUpdate | DownloadUpdate | LocateUpdate | StopUpdate | ProjectHome
            | ReleaseNotes | ThirdParty | IconLicense | FindLicense | AutoUpdates
            | DisableAutoUpdates => {
                return self.update_action(id, w, cx);
            }
            SystemInfo => {
                if !matches!(self.page, Page::Overview | Page::Shortcuts) {
                    return;
                }
                self.page = Page::System;
                self.return_focus = SystemInfo;
                focus = Back;
            }
            Back if self.page == Page::Health => {
                self.page = Page::Notices;
                focus = ServiceHealth;
            }
            Back if self.page == Page::Updates => {
                self.page = Page::Settings;
                #[cfg(windows)]
                self.refresh_startup(w, cx);
                focus = UpdateCenter;
            }
            Back => {
                self.page = Page::Overview;
                focus = self.overview_focus();
            }
            Privacy | Settings | Notices | Details | RecoverSettings => {
                if matches!(id, Settings | RecoverSettings) {
                    self.flush_page();
                }
                if id != Notices && !self.automatic.reading_status() {
                    self.read_automatic(cx);
                }
                if self.page == Page::Overview {
                    self.return_focus = if matches!(id, Details | RecoverSettings) {
                        id
                    } else {
                        Home
                    };
                }
                self.page = match id {
                    Settings | RecoverSettings => Page::Settings,
                    Notices => {
                        self.bell.play(Instant::now());
                        Page::Notices
                    }
                    _ => Page::Privacy,
                };
                if self.page == Page::Settings {
                    if id == RecoverSettings {
                        self.settings_section = if self.storage_unavailable() {
                            settings::Section::Backups
                        } else if self.save_failed {
                            settings::Section::Appearance
                        } else {
                            settings::Section::Background
                        };
                    }
                    self.sync_font(w, cx);
                    #[cfg(windows)]
                    self.refresh_startup(w, cx);
                }
                if matches!(id, Details | RecoverSettings) {
                    focus = Back;
                }
            }
            ToggleTheme if self.prefs.contrast => {
                self.prefs.contrast = false;
                self.refresh_theme(w, cx, true);
            }
            ToggleTheme => {
                self.prefs.mode = if self.scheme == Scheme::Day {
                    Mode::Dark
                } else {
                    Mode::Light
                };
                self.refresh_theme(w, cx, true);
            }
            ScaleDown | ScaleUp | ScaleReset => self.change_scale(id, w, cx),
            FontReset => return self.reset_font(w, cx),
            Auto | Light | Dark | Scheduled | ApplyNight | Blue | Iris | Graphite | Lavender
            | Apricot | Sakura | Ocean | WindowsAccent | Apply | Reset => {
                self.change_settings(id, w, cx)
            }
            Minute => self.minutes = 1,
            Five => self.minutes = 5,
            Sidebar | Split | Workbench => self.choose_layout(id, w, cx),
        }
        if matches!(id, Home | Back | SystemInfo) {
            self.track_page();
        }
        if !self.automatic.editing() {
            self.keys[focus as usize].focus(w, cx);
        }
        cx.notify();
        if id == Details
            && !self.host.borrow().snapshot().has_session
            && matches!(self.host.borrow().state(), device::State::Paired { .. })
        {
            self.connection_action(ReviewShare, w, cx);
        }
    }
    // Intercept Ctrl+Enter before the focused button can treat it as Enter.
    // This shortcut may open a review, never select scope or commit anything.
    fn capture_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.host.borrow_mut().skip_launch();
        if self.opening.visible() {
            self.opening.interrupt();
            return;
        }
        let key = &e.keystroke;
        if self.scale_shortcut(e, w, cx) {
            return;
        }
        if self.ask_close || key.key != "enter" {
            return;
        }
        // Some backends deliver repeat as a release/press pair, with no
        // is_held flag. Releasing Ctrl first must not activate the new focus.
        let repeating = self.shortcut_down
            || self
                .shortcut_release
                .is_some_and(|t| t.elapsed() < Duration::from_millis(80));
        if !repeating && !key.modifiers.control && !e.is_held {
            return;
        }
        self.shortcut_down = true;
        w.prevent_default();
        cx.stop_propagation();
        if repeating
            || e.is_held
            || key.modifiers != gpui::Modifiers::control()
            || self.page != Page::Overview
            || !w.is_window_active()
            || self.host.borrow().snapshot().active
        {
            return;
        }
        if self.storage_unavailable() || self.save_failed {
            self.act(RecoverSettings, w, cx);
            return;
        }
        if self.welcome && self.can_welcome() {
            self.act(SetupServer, w, cx);
            return;
        }
        self.act(Details, w, cx);
        if self.host.borrow().snapshot().has_session
            && matches!(self.host.borrow().state(), device::State::Paired { .. })
        {
            self.connection_action(ReviewShare, w, cx);
        }
    }

    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if e.is_held {
            return;
        }
        let key = &e.keystroke;
        if key.modifiers != gpui::Modifiers::control() && key.modifiers.modified() {
            return;
        }
        if let Some(id) = self.section_key(key.modifiers.control, &key.key, w, cx) {
            self.show_section(id, w, cx);
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        // The server address can span more than one screen. Keep some
        // context between pages when reading it without a pointing device.
        if !key.modifiers.control
            && matches!(key.key.as_str(), "pageup" | "pagedown")
            && let Some(scroll) = self.picture.review_scroll()
        {
            let mut offset = scroll.offset();
            let step = scroll.bounds().size.height * 0.75;
            let dy = if key.key == "pageup" { step } else { -step };
            offset.y = (offset.y + dy).clamp(-scroll.max_offset().y, px(0.));
            scroll.set_offset(offset);
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let action = match (key.modifiers.control, key.key.as_str()) {
            (true, ".") if self.opening.visible() && self.host.borrow().snapshot().active => Pause,
            (true, ".") | (false, "escape") if self.opening.visible() && !self.ask_close => {
                CancelRestore
            }
            (true, ".")
                if matches!(self.page, Page::Updates | Page::Notices)
                    && self.host.borrow().snapshot().active =>
            {
                Pause
            }
            (true, ".") | (false, "escape") if self.automatic.busy() => CancelStartup,
            (true, ".") | (false, "escape")
                if self.host.borrow().state() == device::State::Reading
                    && matches!(self.page, Page::Overview | Page::Privacy)
                    && !self.connect.busy()
                    && !self.ask_close =>
            {
                CancelRestore
            }
            (true, ".") if self.picture.open() => CancelPicture,
            (true, ".") if self.connect.checking_device() => CancelDevice,
            (true, ".") if self.host.borrow().snapshot().active => Pause,
            (true, "q") => {
                self.startup_updates.cancel();
                self.updates.cancel();
                self.clear_picture(w);
                self.leave_lab(cx);
                if self.notice_exit_warning() {
                    self.host.borrow().revisions.expedite();
                    self.ask_close = true;
                    self.keys[CancelClose as usize].focus(w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                self.host.borrow_mut().exit(false);
                cx.quit();
                return;
            }
            (false, "escape") if self.ask_close => CancelClose,
            _ if self.ask_close => return,
            (true, "/") if !e.prefer_character_input => {
                if self.open_shortcuts(None, w, cx) {
                    w.prevent_default();
                    cx.stop_propagation();
                }
                return;
            }
            (false, key)
                if self.page == Page::System && self.device_info.scroll_key(key, ui_factor(w)) =>
            {
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            (false, key) if self.page == Page::Account && self.avatar_key(key, w, cx) => {
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            (true, "w") => {
                cx.stop_propagation();
                if !self.tray && self.prefs.close == preferences::CloseAction::Tray {
                    // Minimize keeps this window. Move focus before cancelling
                    // the form, since a later blur will see it already closed.
                    self.restore_form_focus(w, cx);
                    if self.picture.open() {
                        self.keys[Privacy as usize].focus(w, cx);
                    }
                    self.startup_updates.cancel();
                    self.updates.cancel();
                    self.clear_picture(w);
                    self.leave_lab(cx);
                    w.minimize_window();
                } else if self.should_close(w, cx) {
                    w.remove_window();
                }
                return;
            }
            (false, "f1") if self.can_welcome() => QuickStart,
            (false, "escape") if self.welcome && self.can_welcome() => SkipSetup,
            (false, "escape") if self.page == Page::Overview && self.startup_updates.checking() => {
                CancelAutoCheck
            }
            (false, "escape") if self.page == Page::Overview => {
                self.leave_lab(cx);
                cx.stop_propagation();
                if self.tray {
                    w.remove_window();
                } else {
                    w.minimize_window();
                }
                return;
            }
            (true, ",") => Settings,
            (true, "1") => Home,
            (true, "2") => Privacy,
            (true, "3") => AccountPage,
            (true, "4") if matches!(self.page, Page::Overview | Page::Shortcuts) => SystemInfo,
            (true, "5") => Notices,
            (false, "escape") if self.connect.servers_open() => CancelDevice,
            (false, "escape") if self.page == Page::Account && self.user.confirming_follow() => {
                CancelFollowChange
            }
            (false, "escape") if self.page == Page::Account && self.user.testing() => StopTest,
            (false, "escape") if self.page == Page::Account && self.user.editing() => CancelAccount,
            (true, "t") => ToggleTheme,
            (false, "escape") if self.page == Page::Updates && self.updates.checking() => {
                StopUpdate
            }
            (false, "escape") if self.page == Page::Settings && self.transfer.busy() => {
                CancelImport
            }
            (false, "escape") if self.picture.open() => CancelPicture,
            (false, "escape") if self.page == Page::Privacy && self.connect.picking() => {
                CancelPicker
            }
            (false, "escape") if self.page == Page::Privacy && self.connect.editing() => CloseRules,
            (false, "escape")
                if matches!(self.page, Page::Privacy | Page::Health) && self.connect.testing() =>
            {
                StopTest
            }
            (false, "escape") if self.page == Page::Privacy && self.connect.busy() => CancelDevice,
            (false, "escape") if self.page != Page::Overview => Back,
            _ => return,
        };
        self.act(action, w, cx);
        cx.stop_propagation();
    }
    fn button(
        &self,
        id: Intent,
        label: &'static str,
        selected: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.ink;
        let handle = self.keys[match id {
            #[cfg(windows)]
            DisablePauseKey => EnablePauseKey,
            StopTest => TestServer,
            StopUpdate => CheckUpdate,
            DisableAutoUpdates => AutoUpdates,
            _ => id,
        } as usize]
            .clone();
        let bound_grant = matches!(id, RetryNow | WithdrawApp | WithdrawTitle | WithdrawScreen)
            .then(|| self.host.borrow().snapshot().grant_id);
        let primary = matches!(
            id,
            Details
                | SetupServer
                | ServiceHealth
                | RefreshHealth
                | DownloadUpdate
                | ConfirmPicture
                | SaveStartup
                | RecoverSettings
                | Start
                | Confirm
                | Apply
                | Continue
                | Verify
                | SubmitAccount
                | ApplyAvatar
                | ConfirmAccount
                | EnterServer
                | SubmitRegistration
                | LoginExisting
                | RetryPair
                | AcceptDevice
                | ReviewShare
                | StartShare
                | CommitImport
                | PreviewCleanup
                | SaveRules
                | ReviewServer
                | SaveServer
                | AddSelected
                | KeepRunning
                | Pause
        ) || (id == CheckUpdate && !self.updates.can_download());
        let primary = primary && !(id == Details && self.host.borrow().snapshot().active);
        let foreground = if primary {
            p.on_accent
        } else if selected {
            p.accent
        } else {
            p.text
        };
        row()
            .id(("button", id as usize))
            .track_focus(&handle)
            .role(Role::Button)
            .aria_label(label)
            .map(|button| self.describe_action(button, id, selected))
            .cursor_pointer()
            .rounded(dp(8.))
            .gap(dp(8.))
            .h(dp(36.))
            .flex_none()
            .px(dp(11.))
            .text_size(dp(14.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(foreground))
            .border_1()
            .border_color(transparent_black())
            .when(primary, |e| e.bg(rgb(p.accent)))
            .when(selected, |e| {
                e.bg(rgb(p.selected)).border_color(rgb(p.accent))
            })
            .hover(move |s| {
                if primary {
                    s.bg(rgb(p.primary_hover))
                } else {
                    s.bg(rgb(p.selected)).text_color(rgb(p.accent))
                }
            })
            .active(move |s| {
                if primary {
                    s.bg(rgb(p.primary_pressed))
                } else {
                    s.bg(rgb(p.selected))
                        .border_color(rgb(p.accent))
                        .text_color(rgb(p.text))
                }
            })
            .focus_visible(move |e| {
                if primary {
                    e.border_2().border_color(rgb(p.on_accent)).shadow(vec![
                        BoxShadow::new(px(0.), px(0.), rgb(p.focus).into()).spread_radius(px(2.)),
                    ])
                } else {
                    e.border_2().border_color(rgb(p.focus))
                }
            })
            .on_click(cx.listener(move |s, event, w, cx| {
                // Paging, the wheel and resizing all preserve focus. A first
                // keyboard activation must reveal an offscreen action only.
                if matches!(
                    id,
                    CancelPicture | ZoomPicture | SendPicture | BackToPicture | ConfirmPicture
                ) && let gpui::ClickEvent::Keyboard(key) = event
                    && let Some(scroll) = s.picture.review_scroll()
                    && !picture::action_visible(key.bounds, scroll.bounds())
                {
                    scroll.scroll_to_bottom();
                    cx.notify();
                    return;
                }
                if matches!(
                    id,
                    OpenPicture
                        | PickPresets
                        | AddSelected
                        | CancelPicker
                        | QuickStart
                        | SkipSetup
                        | SetupServer
                        | SetupImport
                        | ServiceHealth
                        | ServerList
                        | AddServer
                        | ReviewServer
                        | RemoveServer
                        | ConfirmServerRemoval
                        | SaveServer
                        | CancelDevice
                        | CancelRestore
                        | RetryRestore
                        | TestServer
                        | StopTest
                        | UpdateCenter
                        | ThirdParty
                        | IconLicense
                        | ProjectHome
                        | ReleaseNotes
                        | FindLicense
                        | FindArchive
                        | VerifyApp
                        | CheckUpdate
                        | DownloadUpdate
                        | LocateUpdate
                        | StopUpdate
                        | CancelStartup
                        | SaveStartup
                        | ForgetStartup
                        | ReloadAutomatic
                        | ReviewStartup
                        | PictureLater
                        | PictureKey
                        | SendPicture
                        | ConfirmPicture
                        | CancelPicture
                        | BackToPicture
                        | ZoomPicture
                        | ScaleDown
                        | ScaleUp
                        | ScaleReset
                        | FontReset
                        | PreviewSettings
                        | LocalBackups
                        | StoreOne
                        | StoreTwo
                        | RecallOne
                        | RecallTwo
                        | EraseOne
                        | EraseTwo
                        | BackupBack
                        | ConfirmBackup
                        | OpenCleanup
                        | CleanOrdinary
                        | CleanHistory
                        | CleanUpdates
                        | CleanNotices
                        | PreviewCleanup
                        | EditCleanup
                        | ConfirmCleanup
                        | ChooseSource
                        | CancelImport
                        | CommitImport
                        | AccountPage
                ) || matches!(
                    s.page,
                    Page::Account | Page::Health | Page::Notices | Page::Shortcuts
                ) {
                    s.clicks.protect(event);
                }
                if let Some(grant_id) = bound_grant {
                    if id == RetryNow {
                        if s.host.borrow_mut().retry(grant_id) {
                            s.retry_motion = Some(Instant::now());
                        }
                    } else {
                        let narrowed = s.host.borrow_mut().revoke(
                            grant_id,
                            match id {
                                WithdrawApp => privacy::Withdrawal::App,
                                WithdrawTitle => privacy::Withdrawal::Title,
                                WithdrawScreen => privacy::Withdrawal::Screen,
                                _ => return,
                            },
                            s.automatic.ticket(),
                        );
                        s.after_withdrawal(narrowed, cx);
                    }
                    // A failed withdrawal can remove Pause before the
                    // next paint. Keep shortcuts on a stable focus target.
                    let next = if id == RetryNow && s.host.borrow().snapshot().active {
                        Pause
                    } else {
                        Privacy
                    };
                    s.keys[next as usize].focus(w, cx);
                    cx.notify();
                } else {
                    s.act(id, w, cx);
                }
            }))
    }
    fn navigation(
        &mut self,
        side: bool,
        small: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.ink;
        let focus = self.keys[Notices as usize].is_focused(w);
        let now = Instant::now();
        self.bell.set_active(self.hovered || focus, now);
        let (icon, animating) = self.bell.render(
            now,
            self.prefs.still || cx.reduce_motion() || !w.is_visible(),
            p.text,
            20. * ui_factor(w),
        );
        if animating {
            w.request_animation_frame();
        }
        let demo = self.fixed.is_some();
        let brand = row().gap(dp(7.)).child(logo(p.accent)).when(!small, |e| {
            e.child(bold("Neko", 22., p.text).font_family(UI_FONT))
        });
        let mut nav = if side {
            col()
                .w(dp(184.))
                .h_full()
                .px(dp(18.))
                .py(dp(24.))
                .border_r_1()
        } else {
            row()
                .w_full()
                .h(dp(if small { 50. } else { TOP_BAR }))
                .px(dp(if small {
                    10.
                } else {
                    ((w.viewport_size().width.as_f32() / ui_factor(w) - MAX_BODY) * 0.5).max(28.)
                }))
                .border_b_1()
        }
        .flex_none()
        .bg(rgb(if side { p.sidebar } else { p.surface }))
        .border_color(rgb(p.line))
        .gap(dp(if small { 2. } else { 6. }))
        .child(
            brand
                .when(side, |e| e.mb(dp(26.)).pl(dp(8.)))
                .when(!side && !small, |e| e.mr(dp(25.))),
        );
        for (id, page, glyph, name) in [
            (Home, Page::Overview, Icon::Home, "概览"),
            (Privacy, Page::Privacy, Icon::Shield, "隐私"),
            (AccountPage, Page::Account, Icon::Account, "账号"),
            (Settings, Page::Settings, Icon::Settings, "设置"),
        ] {
            let on = self.page == page
                || (id == Home && self.page == Page::System)
                || (id == Settings && matches!(self.page, Page::Updates | Page::Shortcuts));
            nav = nav.child(
                self.button(id, name, on, cx)
                    .when(small, |e| e.px(dp(6.)))
                    .when(!small, |e| {
                        e.child(glyph.draw(if on { p.accent } else { p.quiet }, 17.))
                    })
                    .child(name),
            );
        }
        let toggle = if self.system_contrast {
            ("主题设置", Icon::Sun)
        } else if self.prefs.contrast {
            ("退出高对比度", Icon::Sun)
        } else if self.scheme == Scheme::Day {
            ("切换深色", Icon::Moon)
        } else {
            ("切换浅色", Icon::Sun)
        };
        nav.child(div().flex_1())
            .when(demo && !small, |e| {
                e.child(text("演示数据", 12., p.quiet).px(dp(9.)))
            })
            .child(
                row()
                    .gap(dp(3.))
                    .child(
                        self.button(
                            Notices,
                            "本机提醒",
                            matches!(self.page, Page::Notices | Page::Health),
                            cx,
                        )
                        .px(dp(7.))
                        .on_hover(cx.listener(|s, on: &bool, _, cx| {
                            s.hovered = *on;
                            cx.notify();
                        }))
                        .child(icon),
                    )
                    .child(
                        self.button(ToggleTheme, toggle.0, false, cx)
                            .px(dp(7.))
                            .child(toggle.1.draw(p.text, 18.)),
                    ),
            )
    }

    fn secondary(&self, area: f32, tall: f32, w: &mut Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let narrow = area < 580.;
        let now = self.now();
        let current = self.history.current(now);
        let title = match self.page {
            Page::Account if self.user.follows_open() => "关注动态",
            Page::Account => "账号",
            Page::Privacy => "上报与隐私",
            Page::Notices => "本机提醒",
            Page::System => "网络与系统信息",
            Page::Health => "服务体检",
            Page::Updates => self.update_title(),
            Page::Shortcuts => "键盘快捷键",
            Page::Settings if self.maintenance_section() == Some(MaintenanceLogin) => "后台与启动",
            _ => "设置",
        };
        let line = |name: &'static str, value: &'static str| {
            row()
                .w_full()
                .py(dp(15.))
                .justify_between()
                .border_b_1()
                .border_color(rgb(p.line))
                .child(text(name, 14., p.text))
                .child(bold(value, 14., p.text))
        };
        let back_label = if self.page == Page::Account && self.user.follows_open() {
            "返回账号"
        } else if self.page == Page::Updates && (self.updates.reading() || self.maintaining()) {
            "返回更新中心"
        } else if self.can_return_maintenance() {
            "返回版本维护"
        } else if self.page == Page::Updates
            || (self.page == Page::Shortcuts && self.shortcut_origin.0 == Page::Settings)
        {
            "返回设置"
        } else if self.page == Page::Health {
            "返回本机提醒"
        } else if self.picture.review_scroll().is_some() {
            "丢弃截图并返回隐私"
        } else if self.picture.open() {
            "返回隐私"
        } else {
            "返回概览"
        };
        let mut body = col().gap(dp(12.)).w_full().max_w(dp(780.)).child(
            row()
                .gap(dp(12.))
                .child(
                    self.button(Back, back_label, false, cx)
                        .child(Icon::Back.draw(p.text, 18.))
                        .child(if !narrow && self.can_return_maintenance() {
                            "返回版本维护"
                        } else {
                            "返回"
                        })
                        .a11y_disabled(false),
                )
                .child(bold(title, if narrow { 18. } else { 22. }, p.text))
                .when(narrow && self.fixed.is_some(), |e| {
                    e.child(text("演示", 12., p.quiet))
                })
                .when(
                    self.page == Page::Settings
                        && self.maintenance_section() != Some(MaintenanceLogin)
                        && !self.transfer.busy()
                        && !self.automatic.editing(),
                    |e| {
                        e.w_full()
                            .flex_wrap()
                            .child(div().flex_1())
                            .when(self.can_open_shortcuts(), |e| {
                                e.child(
                                    self.button(KeyboardHelp, "键盘快捷键，Ctrl+/", false, cx)
                                        .child(text("键盘快捷键", 14., p.accent))
                                        .when(!narrow, |e| e.child(text("Ctrl+/", 13., p.quiet)))
                                        .a11y_disabled(false),
                                )
                            })
                            .child(
                                self.button(UpdateCenter, self.update_title(), false, cx)
                                    .child(text(self.update_title(), 14., p.accent))
                                    .a11y_disabled(false),
                            )
                    },
                ),
        );
        if self.automatic.editing() {
            return self.editing_settings(body, cx);
        }
        if self.recovering.is_some()
            && matches!(self.page, Page::Settings | Page::Privacy | Page::Notices)
        {
            return body.child(text("核对完成后可继续更改设置。", 14., p.quiet));
        }
        let box_area = col()
            .w_full()
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.line))
            .rounded(dp(12.))
            .px(dp(if narrow { 14. } else { 24. }))
            .py(dp(12.));
        match self.page {
            Page::System => return self.system_body(body, area, tall),
            Page::Health => return self.health_body(body, area, cx),
            Page::Updates => return self.updates_view(body, box_area, narrow, cx),
            Page::Shortcuts => return self.shortcuts_body(body, box_area, area < 680., cx),
            Page::Account => return self.account_body(body, box_area, narrow, tall, w, cx),
            Page::Settings if self.maintenance_section() == Some(MaintenanceLogin) => {
                return body.child(self.background_preferences(box_area.gap(dp(12.)), cx));
            }
            Page::Privacy if self.maintenance_reporting() => {
                return self.automatic_entry(body, box_area.gap(dp(12.)), cx);
            }
            Page::Settings => {
                let viewport = w.viewport_size();
                let factor = ui_factor(w);
                let fits = self.prefs.layout.fits(
                    viewport.width.as_f32() / factor,
                    viewport.height.as_f32() / factor,
                );
                return self.settings(body, narrow, area >= 916., fits, w, cx);
            }
            Page::Notices => {
                let report = self.host.borrow().snapshot();
                let (heading, reason) = match current {
                    None => ("读数已过期", "已隐藏旧值。下一次采样成功后恢复显示。"),
                    Some(_) if self.history.warming_up() => {
                        ("正在计算 CPU 用量", "首个读数需要两次有效采样。")
                    }
                    Some(s) if s.cpu.is_none() && s.memory.is_none() && s.power.is_none() => {
                        ("本次采样失败", "没有获得有效读数。下次采样会自动重试。")
                    }
                    Some(s) if s.cpu.is_none() || s.memory.is_none() || s.power.is_none() => {
                        ("部分读数不可用", "缺少的读数不会按零显示。")
                    }
                    Some(_) => ("本次采样正常", "CPU 和内存趋势只在本机显示。"),
                };
                body = body.child(
                    box_area
                        .gap(dp(10.))
                        .child(bold(heading, 18., p.text))
                        .child(text(reason, 14., p.quiet))
                        .child(line("上报状态", report.status))
                        .child(
                            row()
                                .flex_wrap()
                                .gap(dp(8.))
                                .child(
                                    self.button(ServiceHealth, "一键体检", false, cx)
                                        .child("一键体检")
                                        .a11y_disabled(false),
                                )
                                .when(report.has_session, |e| {
                                    e.child(
                                        self.button(HealthPrivacy, "上报与隐私", false, cx)
                                            .child("上报与隐私")
                                            .a11y_disabled(false),
                                    )
                                }),
                        ),
                );
                #[cfg(windows)]
                if self.persist {
                    return self.notice_panel(body, w, cx);
                }
                body = body.child(text("仅应用内提醒。", 13., p.quiet));
            }
            _ => return self.privacy_body(body, area, w, cx),
        }
        body
    }

    fn scroll_body(&self, content: Div, active: bool) -> AnyElement {
        if let Some(scroll) = self.picture.review_scroll() {
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    content
                        .size_full()
                        .id("picture-scroll")
                        .overflow_y_scroll()
                        .track_scroll(scroll),
                )
                .child(gpui_kit::component::scroll::Scrollbar::vertical(scroll))
                .into_any_element();
        }
        // Reopen at the live controls on start, or the stopped state
        // even when reading older reports.
        let section = self.page as usize
            + 32_768
                * if self.page == Page::Settings {
                    self.settings_section as usize
                } else {
                    0
                }
            + 32 * (self.connect.scroll_step()
                + self.transfer.scroll_step()
                + self.user.scroll_step())
            + 512 * self.picture.scroll_step()
            + 4_096 * usize::from(self.welcome && self.page == Page::Overview)
            + 8_192 * usize::from(self.automatic.editing())
            + 16 * usize::from(self.page == Page::Privacy && active)
            + 16_384 * usize::from(self.transfer.busy() || self.connect.editing());
        content
            .overflow_y_scrollbar()
            .id(("body", section))
            .into_any_element()
    }
}
impl Render for Desktop {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.opening.visible() && !self.ask_close {
            scale_window(w, self.prefs.scale);
            return self.opening_view(cx);
        }
        if !self.opening.visible() {
            self.watch_preferences(cx);
            self.recover_settings(w, cx);
        }
        self.sync_system(w, w.is_visible(), cx);
        scale_window(w, self.prefs.scale);
        self.sync_updates(w, cx);
        #[cfg(windows)]
        self.sync_notice_link();
        let viewport = w.viewport_size();
        let width = viewport.width.as_f32() / ui_factor(w);
        let height = viewport.height.as_f32() / ui_factor(w);
        if self.ask_close {
            return self.close_dialog(width < 380., cx);
        }
        let fits = self.prefs.layout.fits(width, height);
        let side = self.prefs.layout == Layout::Sidebar && fits;
        let p = self.ink;
        let small = width < 700.;
        let countdown = self.page == Page::Privacy && self.automatic.compact_countdown(w);
        let nav = (!countdown).then(|| self.navigation(side, small, w, cx));
        let area = width - if side { 184. } else { 0. };
        let tall = height
            - if side {
                0.
            } else if small {
                50.
            } else {
                TOP_BAR
            };
        let report = self.host.borrow().snapshot();
        let banner = report.active && self.page != Page::Overview && !self.picture.sending();
        let feedback = if self.slow_preferences {
            Some("正在保存偏好，仍可继续操作。")
        } else if self.recovering.is_some() {
            Some(self.save_notice.unwrap_or("正在核对上次保存…"))
        } else if self.save_failed && self.page != Page::Settings && !self.automatic.busy() {
            Some("更改未保存。请打开「设置」核对。")
        } else {
            self.save_notice
        };
        let tall = if banner { tall - 52. } else { tall };
        let update_banner = self.startup_update_banner(cx);
        let tall = if update_banner.is_some() {
            tall - 44.
        } else {
            tall
        };
        let tall = if feedback.is_some() { tall - 36. } else { tall };
        let body = if self.page == Page::Overview {
            self.overview(
                area,
                tall,
                self.prefs.layout == Layout::Split && fits,
                w,
                cx,
            )
        } else {
            self.secondary(area, tall, w, cx)
        };
        div()
            .flex()
            .when(!side, |e| e.flex_col())
            .size_full()
            .font(self.fonts.active.clone())
            .bg(rgb(p.base))
            .text_color(rgb(p.text))
            .capture_any_mouse_down(cx.listener(|s, e, w, cx| {
                s.host.borrow_mut().skip_launch();
                if s.clicks.repeated(e) {
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(Self::capture_key))
            .capture_key_up(cx.listener(|s, e: &gpui::KeyUpEvent, w, cx| {
                if e.keystroke.key == "enter" && s.shortcut_down {
                    s.shortcut_down = false;
                    s.shortcut_release = Some(Instant::now());
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(Self::key))
            .child(accessibility::announcement(
                "report-state",
                report.spoken_status,
            ))
            .child(accessibility::announcement(
                "save-result",
                self.save_status(feedback.is_some()),
            ))
            .children(nav)
            .child(
                col()
                    .id(("startup-stage", self.automatic.scroll_step()))
                    .min_h_0()
                    .flex_1()
                    .children(update_banner)
                    .when_some(feedback, |e, message| {
                        e.child(
                            row()
                                .flex_none()
                                .w_full()
                                .h(dp(36.))
                                .justify_center()
                                .bg(rgb(p.surface))
                                .child(
                                    gpui_kit::component::live_region::LiveRegion::new(
                                        "unsaved-settings",
                                        message,
                                    )
                                    .text_size(dp(13.))
                                    .line_height(dp(19.))
                                    .text_color(rgb(p.warning)),
                                ),
                        )
                    })
                    .when(banner, |e| {
                        e.child(
                            row()
                                .flex_none()
                                .w_full()
                                .h(dp(52.))
                                .items_center()
                                .justify_center()
                                .bg(rgb(p.banner))
                                .child(
                                    row()
                                        .w_full()
                                        .max_w(dp(1048.))
                                        .px(dp(if small { 14. } else { 24. }))
                                        .gap(dp(10.))
                                        .child(bold(report.status, 14., p.text))
                                        .when(!small, |e| {
                                            e.child(text(report.detail, 13., p.quiet))
                                        })
                                        .child(div().flex_1())
                                        .child(
                                            self.button(Pause, "暂停上报", false, cx)
                                                .child("暂停上报")
                                                .a11y_disabled(false),
                                        ),
                                ),
                        )
                    })
                    .child(
                        col()
                            .flex_1()
                            .min_h_0()
                            .items_center()
                            .when(self.page != Page::Overview, |e| {
                                e.p(dp(if countdown {
                                    10.
                                } else if small {
                                    14.
                                } else if matches!(
                                    self.page,
                                    Page::Privacy | Page::Settings | Page::Account | Page::Health
                                ) {
                                    24.
                                } else {
                                    36.
                                }))
                            })
                            .child(body.flex_none())
                            .map(|content| self.scroll_body(content, report.active)),
                    ),
            )
    }
}

fn startup_failure(cx: &mut App) {
    #[cfg(not(windows))]
    eprintln!("无法打开 Neko 窗口，请检查图形设备。");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        let message: Vec<_> = "无法打开 Neko 窗口。请检查显卡驱动，或切回本机桌面后重试。"
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: static title and terminated UTF-16 message stay alive during the call.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                windows_sys::w!("Neko Desktop"),
                MB_ICONERROR,
            );
        }
    }
    cx.quit();
}

fn open_desktop(
    cx: &mut App,
    demo: bool,
    host: device::Host,
    history: History,
    tray: bool,
) -> Task<gpui_kit::Result<(AnyWindowHandle, Entity<Desktop>)>> {
    let mut options = placement::options(cx, !demo);
    if let Some(bar) = &mut options.titlebar {
        bar.title = Some(
            if demo {
                "Neko Desktop · 演示"
            } else {
                "Neko Desktop"
            }
            .into(),
        );
    }
    gpui_kit::open_window(options, cx, move |w, cx| {
        cx.new(|cx| Desktop::new(demo, host, history, tray, w, cx))
    })
}

fn standalone(cx: &mut App) {
    gpui_kit::init(cx);
    let task = open_desktop(
        cx,
        true,
        device::Device::host(true),
        History::default(),
        false,
    );
    cx.spawn(async move |cx| {
        if task.await.is_err() {
            cx.update(startup_failure);
        }
    })
    .detach();
}

fn main() {
    #[cfg(windows)]
    if std::env::var_os("NEKO_NEXT_HOME").is_some() && !flag("--demo") && !flag("--pair-lab") {
        // Do not touch a real resident or fall back to synthetic status.
        if !startup::background() {
            session::isolated_launch();
        }
        std::process::exit(2);
    }
    #[cfg(windows)]
    if !flag("--demo") && !flag("--pair-lab") {
        placement::preload();
    }
    let app = gpui_kit::application();
    #[cfg(not(windows))]
    app.run(standalone);
    #[cfg(windows)]
    // The default GPUI Windows startup panics if graphics initialization fails.
    // Attach explicitly so that failing Direct3D can leave a visible recovery path.
    {
        // A pairing rehearsal never participates in the resident app, even when
        // --tray is present. Standard demo probes keep the close-to-exit contract.
        let host = if flag("--pair-lab") || (flag("--demo") && !flag("--tray")) {
            None
        } else {
            match resident::start(flag("--demo"), flag("--no-tray")) {
                Ok(host) => Some(host),
                Err(resident::StartError::AlreadyRunning) => return,
                Err(resident::StartError::Unavailable) => return session::host_error(),
            }
        };
        app.with_windowing(WindowingRequest::Headless)
            .run(move |cx| {
                let graphics = cx
                    .request_windowing(WindowingRequest::Windowed(GraphicalEnvironment::detect()));
                cx.spawn(async move |cx| {
                    if graphics.await.is_ok() {
                        if let Some((guard, events)) = host {
                            cx.update(|cx| session::run(guard, events, cx));
                        } else {
                            cx.update(standalone);
                        }
                    } else if flag("--demo") && flag("--ci-probe") {
                        drop(host);
                        std::process::exit(77);
                    } else {
                        drop(host);
                        cx.update(startup_failure);
                    }
                })
                .detach();
            });
    }
}
