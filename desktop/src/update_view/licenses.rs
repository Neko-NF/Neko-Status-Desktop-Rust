use super::*;
use crate::local_file;
use gpui_kit::component::input::{Textarea, TextareaState};
use std::sync::atomic::{AtomicBool, Ordering};

const LIMIT: usize = 4 * 1024 * 1024;
const ICONS: &str = include_str!("../../assets/icons/PulsoIcon-LICENSE.txt");

pub(super) enum Reader {
    Loading {
        _task: Task<()>,
    },
    Failed(&'static str),
    Ready {
        source: Intent,
        content: Entity<TextareaState>,
    },
}

impl Reader {
    fn source(&self) -> Intent {
        match self {
            Self::Ready { source, .. } => *source,
            Self::Loading { .. } | Self::Failed(_) => ThirdParty,
        }
    }

    pub(super) fn title(&self) -> &'static str {
        if self.source() == IconLicense {
            "PulsoIcon 开源协议"
        } else {
            "第三方声明"
        }
    }
}

fn document(data: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(data)
        .ok()?
        .trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if !lines.next()?.starts_with("Neko Desktop / ")
        || !lines.next()?.starts_with("Cargo x86_64-pc-windows-msvc")
        || text.contains('\0')
        || !text.contains("===== [1] =====")
        || text.lines().any(|l| l.len() > 16 * 1024)
    {
        return None;
    }
    Some(text.to_owned())
}

fn load_notices() -> Result<String, &'static str> {
    let unavailable = "找不到第三方声明或无法打开。请检查安装文件是否完整。";
    let path = std::env::current_exe()
        .map_err(|_| unavailable)?
        .with_file_name("THIRD-PARTY.txt");
    let bytes = local_file::read(&path, LIMIT).map_err(|e| match e {
        local_file::Error::TooLarge => "声明文件过大，无法在这里打开。",
        local_file::Error::File => unavailable,
    })?;
    document(&bytes).ok_or("无法识别这份声明。请检查安装文件是否完整。")
}

impl Panel {
    pub(crate) fn reading(&self) -> bool {
        self.reader.is_some()
    }
}

impl Desktop {
    pub(crate) fn leave_reader(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(reader) = self.updates.reader.take() {
            self.keys[reader.source() as usize].focus(w, cx);
            cx.notify();
        }
    }

    pub(super) fn license_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.updates.checking() {
            return;
        }
        match id {
            FindLicense => {
                if let Some(Reader::Ready { content, .. }) = &self.updates.reader {
                    content.update(cx, |v, cx| {
                        v.focus(w, cx);
                        v.open_search(false, cx);
                    });
                }
                return;
            }
            IconLicense if !self.updates.reading() => {
                self.show_text(IconLicense, ICONS.into(), w, cx);
            }
            ThirdParty if matches!(self.updates.reader, None | Some(Reader::Failed(_))) => {
                self.keys[Back as usize].focus(w, cx);
                self.updates.reader = Some(self.start_read(w, cx));
            }
            _ => return,
        }
        cx.notify();
    }

    fn show_text(&mut self, source: Intent, body: String, w: &mut Window, cx: &mut Context<Self>) {
        let content = cx.new(|cx| {
            TextareaState::new(w, cx)
                .searchable(true)
                .default_value(body)
        });
        if !self.ask_close
            && w.is_window_active()
            && w.is_visible()
            && (source == IconLicense || self.keys[Back as usize].is_focused(w))
        {
            content.update(cx, |v, cx| v.focus(w, cx));
        }
        self.updates.reader = Some(Reader::Ready { source, content });
    }

    fn start_read(&self, w: &mut Window, cx: &mut Context<Self>) -> Reader {
        static READING: AtomicBool = AtomicBool::new(false);
        let failed = "暂时无法读取第三方声明，请稍后重试。";
        if READING.swap(true, Ordering::AcqRel) {
            return Reader::Failed(failed);
        }
        let (send, receive) = mpsc::sync_channel(1);
        let started = Instant::now();
        if thread::Builder::new()
            .name("read-notices".into())
            .spawn(move || {
                let response = load_notices();
                READING.store(false, Ordering::Release);
                let _ = send.send(response);
            })
            .is_err()
        {
            READING.store(false, Ordering::Release);
            return Reader::Failed(failed);
        }
        let task = cx.spawn_in(w, async move |weak, cx| {
            let result = loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                match receive.try_recv() {
                    Ok(result) => break result,
                    Err(mpsc::TryRecvError::Empty)
                        if started.elapsed() < Duration::from_secs(8) =>
                    {
                        continue;
                    }
                    Err(_) => break Err(failed),
                }
            };
            let _ = weak.update_in(cx, |s, w, cx| {
                if s.page != Page::Updates
                    || !matches!(s.updates.reader, Some(Reader::Loading { .. }))
                {
                    return;
                }
                match result {
                    Ok(body) => s.show_text(ThirdParty, body, w, cx),
                    Err(problem) => s.updates.reader = Some(Reader::Failed(problem)),
                }
                cx.notify();
            });
        });
        Reader::Loading { _task: task }
    }

    pub(super) fn reader_view(
        &self,
        reader: &Reader,
        card: Div,
        narrow: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let card = card.gap(dp(10.)).py(dp(if narrow { 12. } else { 16. }));
        match reader {
            Reader::Loading { .. } => card.child(text("正在打开第三方声明…", 14., p.quiet)),
            Reader::Failed(reason) => card.child(text(*reason, 14., p.warning)).child(
                row().child(
                    self.button(ThirdParty, "重新读取第三方声明", false, cx)
                        .child("重试")
                        .a11y_disabled(false),
                ),
            ),
            Reader::Ready { content, .. } => card
                .child(
                    row()
                        .flex_wrap()
                        .justify_between()
                        .child(text("Neko Status Desktop", 14., p.quiet))
                        .child(
                            self.button(FindLicense, "查找，Ctrl+F", false, cx)
                                .child("查找")
                                .a11y_disabled(false),
                        ),
                )
                .child(
                    Textarea::new(content)
                        .aria_label(reader.title())
                        .readonly(true)
                        .h(dp(if narrow { 260. } else { 340. })),
                ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ICONS, document};

    #[test]
    fn only_plain_bundled_text_with_both_headers_and_a_license_is_accepted() {
        let valid =
            "Neko Desktop / 第三方声明\r\nCargo x86_64-pc-windows-msvc\r\n===== [1] =====\r\nISC";
        assert_eq!(document(valid.as_bytes()).as_deref(), Some(valid));
        assert_eq!(
            document(format!("\u{feff}{valid}").as_bytes()).as_deref(),
            Some(valid)
        );
        for invalid in [
            valid.replace("Cargo", "Example"),
            valid.replace("[1]", "[9]"),
            format!("{valid}\0"),
            format!("{valid}{}", "a".repeat(16384)),
        ] {
            assert!(document(invalid.as_bytes()).is_none());
        }
        assert!(document(b"\xff").is_none());
        assert!(ICONS.contains("ISC License"));
    }
}
