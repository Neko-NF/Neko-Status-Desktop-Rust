use super::*;

impl Desktop {
    pub(super) fn watch_picture(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.picture.task = Some(cx.spawn_in(w, async move |weak, cx| {
            let mut last = None;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if !weak
                    .update_in(cx, |s, w, cx| {
                        let before = s.picture.scroll_step();
                        let change = s.poll_picture(w, cx);
                        let step = s.picture.scroll_step();
                        if before != step || change {
                            if before != step && w.is_visible() && w.is_window_active() {
                                let target = if matches!(s.picture.step, Step::Review(_)) {
                                    OpenPicture
                                } else if s.picture.open() {
                                    CancelPicture
                                } else {
                                    Privacy
                                };
                                s.keys[target as usize].focus(w, cx);
                            }
                            cx.notify()
                        }
                        let clock = match &s.picture.step {
                            Step::Preparing(..)
                            | Step::Capture(_)
                            | Step::Restoring { .. }
                            | Step::Inspecting(..)
                            | Step::Checking(..)
                            | Step::Sending(..) => None,
                            Step::Review(p) => Some((p.start.remaining(SECONDS), p.can_send())),
                            _ => return false,
                        };
                        if clock != last {
                            last = clock;
                            cx.notify()
                        }
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
    }

    fn poll_picture(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let window = guard::Foreground::read(w);
        let epoch = self.picture.epoch;
        let hwnd = self.picture.hwnd;
        let foreground =
            || w.is_window_active() && w.is_visible() && trigger::preview_allowed(window);
        if !self.picture.open() {
            return false;
        }
        if epoch != guard::generation()
            || !guard::monitor_ready()
            || self.page != Page::Privacy
            || hwnd != window.handle()
            || self.ask_close
        {
            self.clear_picture(w);
            return true;
        }
        if matches!(
            self.picture.step,
            Step::Inspecting(..) | Step::Review(_) | Step::Checking(..)
        ) && (!self
            .picture
            .source
            .as_ref()
            .is_some_and(|s| s.matches(&self.profile))
            || !self.ready_for_picture()
            || self.target() != self.picture.recipient)
        {
            self.picture.fail(DISCARD, w);
            return true;
        }
        match &mut self.picture.step {
            Step::Preparing(check, method) => {
                if !foreground() {
                    self.clear_picture(w);
                    return true;
                }
                let method = *method;
                let Some(result) = check.poll(&mut self.profile) else {
                    return false;
                };
                if let Err(reason) = result.and_then(|file| self.take_picture(method, file, window))
                {
                    self.picture.fail(reason, w);
                }
                true
            }
            Step::Capture(worker) => {
                let mut result = match worker.rx.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Empty) if worker.start.remaining(21) > 0 => {
                        return false;
                    }
                    Err(_) => Err("截图中断或已超时，请重试。"),
                };
                if worker.cancel.load(Ordering::Acquire) || crate::sharing::pause_key_pending() {
                    result = Err("已取消本次截图。");
                } else if worker.start.remaining(21) == 0 {
                    result = Err(DISCARD);
                }
                if !trigger::restore(hwnd, epoch) {
                    self.picture.fail("未能恢复原窗口，截图已取消。", w);
                } else {
                    self.picture.step = Step::Restoring {
                        since: Start::now(),
                        result,
                    };
                }
                true
            }
            Step::Restoring { since, .. } => {
                if since.remaining(15) == 0 {
                    self.picture.fail(DISCARD, w);
                    return true;
                }
                if !foreground() {
                    return false;
                }
                let Step::Restoring { result, since } = self.picture.take(w) else {
                    return false;
                };
                match result.and_then(|frame| {
                    let check = self.profile.check_file()?;
                    Ok(Step::Inspecting(check, frame, since))
                }) {
                    Ok(pending) => self.picture.step = pending,
                    Err(reason) => self.picture.fail(reason, w),
                }
                true
            }
            Step::Inspecting(check, _, since) => {
                if !foreground() || since.remaining(15) == 0 {
                    self.picture.fail(DISCARD, w);
                    return true;
                }
                let Some(result) = check.poll_read(&self.profile) else {
                    return false;
                };
                let Step::Inspecting(_, (frame, pixels), _) = self.picture.take(w) else {
                    return false;
                };
                let preview = result.and_then(|file| {
                    if !file.matches(&self.profile)
                        || !trigger::preview_allowed(window)
                        || epoch != guard::generation()
                    {
                        return Err(DISCARD);
                    }
                    Preview::new(frame, pixels).ok_or("无法预览成图，已丢弃。")
                });
                match preview {
                    Ok(view) => self.picture.step = Step::Review(view),
                    Err(reason) => self.picture.fail(reason, w),
                }
                true
            }
            Step::Review(preview) => {
                if !foreground() || preview.start.remaining(SECONDS) == 0 {
                    self.picture.fail(DISCARD, w);
                    return true;
                }
                if preview.visibility.get() == Visibility::Failed {
                    self.picture.fail("图片显示失败，已丢弃。", w);
                    return true;
                }
                let state = preview.visibility.get();
                if state == Visibility::Reviewed {
                    return false;
                }
                // Monitor movement and unrelated topmost windows can change
                // the physical coverage even if GPUI does not repaint.
                let next = match preview.area.get() {
                    None => Visibility::Clipped,
                    Some(_) if !guard::screen_on() => Visibility::ScreenUnavailable,
                    Some(area) => state.observe(area.fits(window), Instant::now()),
                };
                preview.visibility.set(next);
                state != next && !matches!(next, Visibility::Timing { .. })
            }
            Step::Checking(check, ..) => {
                if !foreground() || !guard::screen_on() {
                    self.picture.fail(DISCARD, w);
                    return true;
                }
                let Some(result) = check.poll(&mut self.host.borrow_mut(), &self.profile) else {
                    return false;
                };
                let Step::Checking(_, request, start) = self.picture.take(w) else {
                    return false;
                };
                match result.and_then(|verified| {
                    if !self.ready_for_picture() || self.target() != self.picture.recipient {
                        return Err(DISCARD);
                    }
                    self.host
                        .borrow_mut()
                        .send_screenshot(*request, &self.profile, verified)
                }) {
                    Ok(transfer) => self.picture.step = Step::Sending(transfer, start),
                    Err(reason) => {
                        if self.host.borrow().state() == device::State::Locked {
                            self.read_automatic(cx);
                        }
                        self.picture.fail(reason, w);
                    }
                }
                true
            }
            Step::Sending(transfer, start) => {
                if let Some(feedback) = transfer.poll() {
                    self.picture.step = Step::Done(feedback);
                } else if !foreground() || start.remaining(23) == 0 {
                    self.picture
                        .fail("未能确认发送结果，服务器仍可能收到图片。", w);
                } else {
                    return false;
                }
                true
            }
            _ => false,
        }
    }
}
