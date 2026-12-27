//! Bridge between the Windows host and the single GPUI application.
//! Only weak references cross a close. No hidden view retains the graph or inputs.
use super::{Desktop, History, flag, open_desktop, resident::*, startup_failure};
use gpui_kit::{AnyWindowHandle, App, AsyncApp, QuitMode, WeakEntity};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::{Win32::UI::WindowsAndMessaging::*, w};

type View = (AnyWindowHandle, WeakEntity<Desktop>);

pub fn isolated_launch() {
    // SAFETY: static, terminated text and no owner.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            w!("检测到旧版的隔离环境，Neko 未启动。请退出旧版测试环境，再从应用文件夹打开 Neko。"),
            w!("Neko Desktop"),
            MB_ICONWARNING,
        );
    }
}

pub fn host_error() {
    // SAFETY: static, nul-terminated UTF-16 strings and no owner.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            w!("无法连接 Neko 的本机采样进程。请检查已有实例，稍后重试。"),
            w!("Neko Desktop"),
            MB_ICONERROR,
        );
    }
}

fn raise(handle: AnyWindowHandle, cx: &mut AsyncApp) -> bool {
    let result = handle.update(cx, |_, window, _| {
        let RawWindowHandle::Win32(win) = HasWindowHandle::window_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        Some(win.hwnd.get())
    });
    let Ok(hwnd) = result else { return false };
    if let Some(raw) = hwnd {
        // SAFETY: fresh GPUI window on this thread, no intervening yield. Finish the
        // GPUI borrow before USER32 dispatches activation. Respect foreground locks.
        unsafe {
            let hwnd = raw as _;
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
    true
}

fn show_notice(view: &View, click: notifications::Click, cx: &mut AsyncApp) {
    let (window, weak) = view;
    if click.valid()
        && let Some(v) = weak.upgrade()
    {
        let _ = window.update(cx, |_, w, cx| {
            v.update(cx, |s, cx| {
                // A shell callback may raise the app, never confirm a pending
                // action or discard an open form on a user's behalf.
                if click.valid()
                    && matches!(
                        s.page,
                        super::Page::Overview | super::Page::System | super::Page::Privacy
                    )
                    && !s.opening.visible()
                    && !s.ask_close
                    && !s.automatic.busy()
                    && !s.picture.open()
                    && !s.connect.busy()
                    && !s.connect.testing()
                    && !s.transfer.busy()
                    && !s.host.borrow().account.busy()
                {
                    if let Some(tag) = click.activity() {
                        s.open_alert(tag, w, cx);
                    } else {
                        s.act(super::Intent::Notices, w, cx);
                    }
                }
            })
        });
    }
}

pub fn run(guard: Guard, events: async_channel::Receiver<Event>, cx: &mut App) {
    gpui_kit::init(cx);
    let mut guard = Some(guard);
    cx.on_app_quit(move |_| {
        drop(guard.take());
        async {}
    })
    .detach();

    // Serial consumption also serializes asynchronous window creation. A burst
    // of launches or clicks can only raise the same window.
    cx.spawn(async move |cx| {
        let demo = flag("--demo");
        let host = crate::device::Device::host(demo);
        let mut view: Option<View> = None;
        let mut history = History::default();
        let mut tray = false;
        let mut start_hidden = crate::startup::background();
        let mut awaiting_pairing = false;
        loop {
            // A background login has no window to poll the cold opening.
            // Keep the tray responsive until a visible view takes over.
            let event = if awaiting_pairing {
                match events.try_recv() {
                    Ok(event) => event,
                    Err(async_channel::TryRecvError::Closed) => break,
                    Err(async_channel::TryRecvError::Empty) => {
                        let ready = host.borrow_mut().poll_restore();
                        let Some(launch) = ready else {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(50))
                                .await;
                            continue;
                        };
                        awaiting_pairing = false;
                        if !launch || !matches!(host.borrow().cold_start, Some(Ok(_))) {
                            continue;
                        }
                        Event::Open
                    }
                }
            } else {
                let Ok(event) = events.recv().await else {
                    break;
                };
                event
            };
            if crate::desktop_guard::closing()
                && !matches!(&event, Event::TrayExit(_) | Event::Exit)
            {
                continue;
            }
            if view.as_ref().is_some_and(|(handle, weak)| {
                weak.upgrade().is_none() || !cx.update(|cx| cx.windows().contains(handle))
            }) {
                view = None;
                host.borrow_mut().skip_launch();
                awaiting_pairing = host.borrow().state() == crate::device::State::Reading;
            }
            // A busy channel can coalesce the hotkey wakeup with any resident event.
            if crate::sharing::pause_key_pending()
                && !matches!(&event, Event::Exit | Event::TrayExit(_))
            {
                host.borrow_mut().skip_launch();
                let _ = host.borrow().snapshot();
                let applied = if let Some((window, weak)) = &view
                    && let Some(v) = weak.upgrade()
                {
                    window
                        .update(cx, |_, w, cx| {
                            v.update(cx, |s, cx| s.pause_pending_sharing(w, cx));
                        })
                        .is_ok()
                } else {
                    true
                };
                if applied {
                    crate::sharing::finish_hotkey_pause();
                }
            }
            let notice = match &event {
                Event::Notice(click) if click.valid() => Some(*click),
                Event::Notice(_) => continue,
                _ => None,
            };
            if matches!(&event, Event::Exit | Event::TrayExit(_))
                && let Some((_, weak)) = &view
                && let Some(v) = weak.upgrade()
            {
                v.update(cx, |s, _| s.cancel_automatic());
            }
            match event {
                Event::Exit => {
                    let started = std::time::Instant::now();
                    host.borrow().account.stop_alerts();
                    host.borrow_mut().pause();
                    host.borrow().account.finish_alerts(started);
                    break;
                }
                Event::TrayExit(wait) => {
                    let started = std::time::Instant::now();
                    host.borrow().account.stop_alerts();
                    if let Some(wait) = wait {
                        wait.finish();
                    }
                    host.borrow_mut().finish_withdrawals(started);
                    host.borrow().account.finish_alerts(started);
                    break;
                }
                Event::PauseKeyChanged => {
                    if let Some((_, weak)) = &view
                        && let Some(v) = weak.upgrade()
                    {
                        v.update(cx, |_, cx| cx.notify());
                    }
                    continue;
                }
                Event::Paused => {
                    host.borrow_mut().skip_launch();
                    // The shell already cancelled its generation. A late UI
                    // wakeup must not cancel a subsequent consent.
                    if let Some((_, weak)) = &view
                        && let Some(v) = weak.upgrade()
                    {
                        v.update(cx, |_, cx| cx.notify());
                    }
                    continue;
                }
                Event::Open | Event::Notice(_) => {
                    start_hidden = false;
                    if std::mem::take(&mut awaiting_pairing) || view.is_some() {
                        host.borrow_mut().skip_launch();
                    }
                    if let Some(current) = &view
                        && raise(current.0, cx)
                    {
                        if let Some(click) = notice {
                            show_notice(current, click, cx);
                        }
                        continue;
                    }
                }
                Event::Tray(available) => {
                    tray = available;
                    cx.update(|cx| {
                        cx.set_quit_mode(if tray {
                            QuitMode::Explicit
                        } else {
                            QuitMode::LastWindowClosed
                        })
                    });
                    // Only the first successful registration may suppress the
                    // launch window. A missing tray always needs a visible exit.
                    if (std::mem::take(&mut start_hidden) || awaiting_pairing) && tray {
                        awaiting_pairing = host.borrow().state() == crate::device::State::Reading;
                        continue;
                    }
                    if !tray {
                        awaiting_pairing = false;
                        host.borrow_mut().skip_launch();
                    }
                    if let Some((_, weak)) = &view
                        && let Some(v) = weak.upgrade()
                    {
                        v.update(cx, |v, cx| {
                            v.tray = tray;
                            cx.notify();
                        });
                        continue;
                    }
                    // First registration opens the main view. A subsequent
                    // registration failure must never leave an invisible host.
                }
                Event::Sample(latest) => {
                    host.borrow().sync_startup_menu();
                    history = latest;
                    if let Some((window, weak)) = &view
                        && let Some(v) = weak.upgrade()
                    {
                        let _ = window.update(cx, |_, w, cx| {
                            v.update(cx, |s, cx| {
                                s.history = history.clone();
                                if w.is_visible() {
                                    s.sync_accessibility(w, cx);
                                    cx.notify();
                                }
                            })
                        });
                    }
                    continue;
                }
            }
            let open = cx.update(|cx| open_desktop(cx, demo, host.clone(), history.clone(), tray));
            match open.await {
                Ok((handle, entity)) => {
                    let current = (handle, entity.downgrade());
                    if let Some(click) = notice {
                        show_notice(&current, click, cx);
                    }
                    view = Some(current);
                }
                Err(_) => {
                    host.borrow_mut().pause();
                    cx.update(startup_failure);
                    return;
                }
            }
        }
        // A tray exit can arrive after release of the last view.
        let revisions = host.borrow().revisions.clone();
        revisions.expedite();
        for _ in 0..15 {
            if !revisions.writing_preferences() {
                break;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(10))
                .await;
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}
