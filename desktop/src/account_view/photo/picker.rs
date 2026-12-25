use super::*;
use std::{path::PathBuf, time::SystemTime};
use zeroize::Zeroize;

const PICKER: &str = "未能打开文件选择器，请重试或拖入一张图片。";

pub(super) const EXPIRED: &str = "图片选择已过期，请重新选择。";
const ONE: &str = "请一次选择一张本机图片。";
const HOLD: Duration = Duration::from_secs(30);

pub(super) struct Selection {
    path: PathBuf,
    at: Instant,
    wall: SystemTime,
}

impl Drop for Selection {
    fn drop(&mut self) {
        std::mem::take(&mut self.path)
            .into_os_string()
            .into_encoded_bytes()
            .zeroize();
    }
}

impl Selection {
    fn new(path: PathBuf) -> Result<Self, &'static str> {
        let file = Self {
            path,
            at: Instant::now(),
            wall: SystemTime::now(),
        };
        crate::avatar::selectable(&file.path)
            .then_some(file)
            .ok_or(ONE)
    }

    pub(super) fn fresh(&self) -> bool {
        self.at.elapsed() < HOLD && self.wall.elapsed().is_ok_and(|age| age < HOLD)
    }

    pub(super) fn ready(&self) -> bool {
        self.fresh() && self.at.elapsed() >= DELAY
    }
}

#[derive(Debug, PartialEq, Eq)]
enum DropAction {
    Open,
    Ask,
}

impl EditSession {
    #[cfg(any(windows, test))]
    fn paste_requested(&self, event: &KeyDownEvent) -> bool {
        matches!(self.phase, Phase::Choose | Phase::DropTarget)
            && !event.is_held
            && !event.prefer_character_input
            && event.keystroke.key == "v"
            && event.keystroke.modifiers == gpui::Modifiers::control()
    }

    fn accept_drop(&self, focused: bool) -> Option<DropAction> {
        match self.phase {
            Phase::Choose if focused => Some(DropAction::Open),
            Phase::Choose | Phase::DropTarget => Some(DropAction::Ask),
            _ => None,
        }
    }

    fn resume(&mut self) -> Option<Selection> {
        if !self.enabled || !matches!(&self.phase, Phase::Pending(file) if file.ready()) {
            return None;
        }
        self.enabled = false;
        let Phase::Pending(file) = std::mem::replace(&mut self.phase, Phase::DropTarget) else {
            return None;
        };
        Some(file)
    }
}

impl Desktop {
    pub(super) fn choose_avatar(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择头像".into()),
        });
        self.await_file(w, cx, async move {
            match picked.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => Ok(paths.pop()),
                Ok(Ok(None)) => Ok(None),
                _ => Err(PICKER),
            }
        });
    }

    fn await_file(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        picked: impl Future<Output = Result<Option<PathBuf>, &'static str>> + 'static,
    ) {
        let Some(edit) = &mut self.user.avatar else {
            return;
        };
        edit.take(cx);
        if let Some(icon) = self.user.icon.take() {
            cx.drop_image(icon, None);
        }
        edit.id = uuid::Uuid::new_v4();
        let id = edit.id;
        edit.phase = Phase::Picking;
        self.user.warning = None;
        edit.work = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = picked
                .await
                .and_then(|path| path.map(Selection::new).transpose());
            // The Windows shell resolves the prompt just before it hands
            // focus back. Do not open the file while Neko is in the background.
            for _ in 0..20 {
                if weak
                    .update_in(cx, |s, w, _| {
                        s.user.avatar.as_ref().is_none_or(|edit| edit.id != id)
                            || !s.user.selecting_avatar()
                            || s.avatar_focused(w)
                    })
                    .unwrap_or(true)
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            let _ = weak.update_in(cx, |s, w, cx| {
                if s.user.avatar.as_ref().is_none_or(|edit| edit.id != id)
                    || !s.user.selecting_avatar()
                {
                    return;
                }
                if !s.avatar_current() || !w.is_visible() {
                    s.close_account(cx);
                    return;
                }
                if !s.avatar_focused(w) {
                    match result {
                        Ok(Some(file)) => s.hold_avatar(file, w, cx),
                        Ok(None) => s.reset_drop(None, w, cx),
                        Err(reason) => s.reset_drop(Some(reason), w, cx),
                    }
                    return;
                }
                match result {
                    Ok(Some(file)) => s.load_avatar(file, w, cx),
                    Ok(None) => {
                        if let Some(edit) = &mut s.user.avatar {
                            edit.take(cx);
                        }
                        s.load_current_avatar();
                        s.keys[ChooseAvatar as usize].focus(w, cx);
                        cx.notify();
                    }
                    Err(reason) => s.photo_error(reason, w, cx),
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn drop_avatar(
        &mut self,
        paths: &ExternalPaths,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !w.is_visible() || !self.avatar_current() {
            return;
        }
        let Some(edit) = &self.user.avatar else {
            return;
        };
        let Some(action) = edit.accept_drop(self.avatar_focused(w)) else {
            return;
        };
        let selection = match paths.0.as_slice() {
            [path] => Selection::new(path.clone()),
            _ => Err(ONE),
        };
        match (action, selection) {
            (DropAction::Open, Ok(file)) => self.load_avatar(file, w, cx),
            (DropAction::Open, Err(reason)) => self.photo_error(reason, w, cx),
            (DropAction::Ask, Ok(file)) => self.hold_avatar(file, w, cx),
            (DropAction::Ask, Err(reason)) => self.reset_drop(Some(reason), w, cx),
        }
    }

    pub(super) fn reset_drop(
        &mut self,
        warning: Option<&'static str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(icon) = self.user.icon.take() {
            cx.drop_image(icon, None);
        }
        if let Some(edit) = &mut self.user.avatar {
            edit.take(cx);
            edit.phase = Phase::DropTarget;
            self.user.warning = warning;
            self.keys[ChooseAvatar as usize].focus(w, cx);
            cx.notify();
        }
    }

    fn hold_avatar(&mut self, file: Selection, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_drop(None, w, cx);
        if let Some(edit) = &mut self.user.avatar {
            edit.phase = Phase::Pending(file);
            self.keys[CancelAccount as usize].focus(w, cx);
        }
    }

    pub(super) fn continue_avatar(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.avatar_focused(w)
            && let Some(file) = self.user.avatar.as_mut().and_then(EditSession::resume)
        {
            self.load_avatar(file, w, cx);
        }
    }

    #[cfg(windows)]
    pub(super) fn paste_avatar(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .user
            .avatar
            .as_ref()
            .is_some_and(|edit| edit.paste_requested(event))
            || !self.avatar_focused(w)
        {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        match crate::avatar::Paste::requested() {
            Ok(paste) => self.load_source(w, cx, move |current| paste.read(current)),
            Err(reason) => self.photo_error(reason, w, cx),
        }
    }

    fn load_avatar(&mut self, file: Selection, w: &mut Window, cx: &mut Context<Self>) {
        self.load_source(w, cx, move |_| {
            if file.fresh() {
                Source::open(&file.path).map_err(|e| e.message())
            } else {
                Err(EXPIRED)
            }
        })
    }

    fn load_source(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        read: impl FnOnce(&dyn Fn() -> bool) -> Result<Source, &'static str> + Send + 'static,
    ) {
        if !self.avatar_focused(w) {
            self.close_account(cx);
            return;
        }
        let Some(edit) = &mut self.user.avatar else {
            return;
        };
        if let Some(icon) = self.user.icon.take() {
            cx.drop_image(icon, None);
        }
        let owner = Arc::new(());
        let waiting = Arc::downgrade(&owner);
        edit.phase = Phase::Loading { _owner: owner };
        self.user.warning = None;
        edit.id = uuid::Uuid::new_v4();
        let id = edit.id;
        let epoch = self.user.epoch;
        let foreground = guard::Foreground::read(w);
        let read = cx.background_executor().spawn(async move {
            let current = || {
                foreground.valid() && guard::generation() == epoch && waiting.upgrade().is_some()
            };
            if !current() {
                return None;
            }
            let result = read(&current);
            current().then_some(result)
        });
        edit.work = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = read.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if s.user.avatar.as_ref().is_none_or(|edit| {
                    edit.id != id || !matches!(edit.phase, Phase::Loading { .. })
                }) {
                    return;
                }
                if !s.avatar_focused(w) {
                    s.close_account(cx);
                    return;
                }
                let Some(result) = result else {
                    s.close_account(cx);
                    return;
                };
                match result {
                    Ok(source) => {
                        if let Some(edit) = &mut s.user.avatar {
                            edit.work = None;
                            edit.phase = Phase::Crop(Box::new(Draft {
                                source: Arc::new(source),
                                crop: Crop::default(),
                                frame: None,
                                drag: None,
                                applied: false,
                            }));
                            s.keys[ResetAvatar as usize].focus(w, cx);
                            s.render_avatar(w, cx);
                        }
                    }
                    Err(reason) => s.photo_error(reason, w, cx),
                }
            });
        }));
        self.keys[CancelAccount as usize].focus(w, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{DELAY, DropAction, EditSession, HOLD, Phase, Selection, Stamp};
    use crate::{account::Identity, avatar::Current, protocol::account::Profile};
    use std::time::{Instant, SystemTime};

    fn edit(phase: Phase) -> EditSession {
        EditSession {
            id: uuid::Uuid::new_v4(),
            uid: 17,
            revision: 3,
            previous: Stamp::Empty,
            start: Instant::now(),
            phase,
            work: None,
            enabled: false,
        }
    }

    fn file() -> Selection {
        let path = if cfg!(windows) {
            r"C:\synthetic\unread.png"
        } else {
            "/synthetic/unread.png"
        };
        Selection::new(path.into()).unwrap()
    }

    #[test]
    fn only_a_foreground_drop_without_prior_blur_can_bypass_the_prompt() {
        let mut draft = edit(Phase::Choose);
        assert_eq!(draft.accept_drop(true), Some(DropAction::Open));
        assert_eq!(draft.accept_drop(false), Some(DropAction::Ask));
        draft.phase = Phase::DropTarget;
        for focused in [false, true] {
            assert_eq!(draft.accept_drop(focused), Some(DropAction::Ask));
        }
        draft.phase = Phase::Pending(file());
        assert_eq!(draft.accept_drop(true), None);
        assert_eq!(draft.accept_drop(false), None);
        assert!(draft.resume().is_none());
        let Phase::Pending(file) = &mut draft.phase else {
            panic!()
        };
        file.at -= DELAY;
        draft.enabled = draft.ready();
        assert!(draft.resume().is_some());
        assert!(draft.resume().is_none());
    }

    #[test]
    fn reject_nonlocal_names_and_late_or_clock_shifted_selections_before_io() {
        for path in [
            "",
            "../hidden.png",
            "relative.png",
            "https://example.invalid/a.png",
        ] {
            assert!(Selection::new(path.into()).is_err());
        }
        for case in 0..3 {
            let mut file = file();
            file.at -= DELAY;
            match case {
                0 => file.at -= HOLD,
                1 => file.wall -= HOLD,
                _ => file.wall = SystemTime::now() + HOLD,
            }
            let mut draft = edit(Phase::Pending(file));
            draft.enabled = true;
            assert!(!draft.ready());
            assert!(draft.resume().is_none());
        }
    }

    #[test]
    fn a_second_login_for_the_same_uid_and_site_cannot_receive_the_selection() {
        let draft = edit(Phase::Pending(file()));
        let profile = Profile {
            id: 17,
            username: "sample".to_owned(),
            email: None,
            email_known: false,
            avatar: Current::read(Some(None)),
            admin: false,
        };
        let site = "https://example.invalid";
        let mut who = Identity {
            revision: 3,
            uid: 17,
            site,
            expires: Some(101),
            saved: false,
            renewal_until: 110,
            check_password: false,
            profile: Some(&profile),
        };
        assert!(draft.matches(&who, site, 100));
        assert!(!draft.matches(&who, site, 101));
        assert!(!draft.matches(&who, "https://other.invalid", 100));
        who.revision += 1;
        assert!(!draft.matches(&who, site, 100));
        who.revision -= 1;
        who.uid += 1;
        assert!(!draft.matches(&who, site, 100));
    }

    #[test]
    fn only_a_single_explicit_ctrl_v_in_the_picker_accepts_a_paste() {
        use gpui_kit::{KeyDownEvent, Keystroke};
        let mut event = KeyDownEvent {
            keystroke: Keystroke::parse("ctrl-v").unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        assert!(edit(Phase::Choose).paste_requested(&event));
        assert!(edit(Phase::DropTarget).paste_requested(&event));
        for phase in [
            Phase::Pending(file()),
            Phase::Picking,
            Phase::Removing(Instant::now()),
        ] {
            assert!(!edit(phase).paste_requested(&event));
        }
        event.is_held = true;
        assert!(!edit(Phase::Choose).paste_requested(&event));
        event.is_held = false;
        event.prefer_character_input = true;
        assert!(!edit(Phase::Choose).paste_requested(&event));
        event.prefer_character_input = false;
        for key in ["ctrl-c", "v", "ctrl-shift-v", "ctrl-alt-v"] {
            event.keystroke = Keystroke::parse(key).unwrap();
            assert!(!edit(Phase::Choose).paste_requested(&event));
        }
    }
}
