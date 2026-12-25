//! Only an unread selection can wait for the foreground. Losing focus
//! still discards all decoded images and cropped drafts.
use super::*;
use crate::{
    avatar::{Crop, Preview, SIDE, Source, Stamp},
    protocol::account::{Edit, EditError, Profile},
};
use std::{cell::Cell, rc::Rc};
use zeroize::Zeroizing;

mod crop;
mod picker;
mod view;

const DELAY: Duration = Duration::from_millis(600);
const LIMIT: Duration = Duration::from_secs(300);
const STALE: &str = "账号或登录状态已变化，未保存头像。请重新核对个人信息。";
const FAILED: &str = "预览失败，未上传头像。请重新选择图片。";

fn image(mut pixels: Zeroizing<Vec<u8>>) -> Option<Arc<RenderImage>> {
    let raw = image::RgbaImage::from_raw(SIDE, SIDE, std::mem::take(&mut *pixels))?;
    Some(Arc::new(RenderImage::new([image::Frame::new(raw)])))
}

type Painted = Rc<Cell<Option<Result<Instant, ()>>>>;

struct Frame {
    image: Arc<RenderImage>,
    png: Preview,
    painted: Painted,
    crop: Crop,
}

struct Draft {
    source: Arc<Source>,
    crop: Crop,
    frame: Option<Frame>,
    drag: Option<(Point<Pixels>, Crop)>,
    applied: bool,
}

enum Phase {
    Choose,
    DropTarget,
    Picking,
    Pending(picker::Selection),
    Loading { _owner: Arc<()> },
    Crop(Box<Draft>),
    Removing(Instant),
}

pub(super) struct EditSession {
    id: uuid::Uuid,
    uid: i32,
    revision: u64,
    previous: Stamp,
    start: Instant,
    phase: Phase,
    work: Option<Task<()>>,
    enabled: bool,
}

impl EditSession {
    pub(super) fn short_crop(&self, available: f32) -> bool {
        available < 404. && matches!(self.phase, Phase::Crop(_))
    }

    pub(super) fn step(&self) -> usize {
        match &self.phase {
            Phase::Choose | Phase::DropTarget => 8,
            Phase::Picking | Phase::Loading { .. } => 9,
            Phase::Pending(_) => 13,
            Phase::Crop(draft) if !draft.applied => 10,
            Phase::Crop(_) => 11,
            Phase::Removing(_) => 12,
        }
    }

    fn matches(&self, who: &account::Identity<'_>, site: &str, now: i64) -> bool {
        self.revision == who.revision
            && who.uid == self.uid
            && who.site == site
            && who.expires.is_some_and(|until| until > now)
            && who.profile.is_some_and(|profile| self.same(profile))
            && self.start.elapsed() < LIMIT
    }

    fn same(&self, profile: &Profile) -> bool {
        self.uid == profile.id && self.previous == profile.avatar.stamp
    }

    fn ready(&self) -> bool {
        match &self.phase {
            Phase::Removing(at) => at.elapsed() >= DELAY,
            Phase::Pending(file) => file.ready(),
            Phase::Crop(draft) if self.work.is_none() => {
                draft.frame.as_ref().is_some_and(|frame| {
                    draft.drag.is_none()
                        && frame.crop == draft.crop
                        && matches!(frame.painted.get(), Some(Ok(at)) if at.elapsed() >= DELAY)
                })
            }
            _ => false,
        }
    }

    fn take(&mut self, cx: &mut App) -> Option<Preview> {
        self.enabled = false;
        self.work = None;
        let old = std::mem::replace(&mut self.phase, Phase::Choose);
        if let Phase::Crop(mut draft) = old
            && let Some(frame) = draft.frame.take()
        {
            cx.drop_image(frame.image, None);
            return Some(frame.png);
        }
        None
    }
}

impl Panel {
    pub(super) fn awaiting_avatar_source(&self) -> bool {
        matches!(
            self.avatar.as_ref().map(|e| &e.phase),
            Some(Phase::Choose | Phase::DropTarget | Phase::Picking | Phase::Pending(_))
        )
    }

    pub(super) fn drop_target(&self) -> bool {
        matches!(
            self.avatar.as_ref().map(|e| &e.phase),
            Some(Phase::DropTarget | Phase::Pending(_))
        )
    }

    fn selecting_avatar(&self) -> bool {
        matches!(
            self.avatar.as_ref().map(|edit| &edit.phase),
            Some(Phase::Picking)
        )
    }

    pub(super) fn clear_images(&mut self, cx: &mut App) {
        if let Some(icon) = self.icon.take() {
            cx.drop_image(icon, None);
        }
        if let Some(mut edit) = self.avatar.take() {
            edit.take(cx);
        }
    }
}

impl Desktop {
    // Explorer must be able to take focus to begin a file drag. Leave a
    // blank drop target, never an identity, a previous photo or a draft.
    pub(crate) fn hide_avatar_source(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.user.awaiting_avatar_source() || !self.avatar_current() {
            return false;
        }
        if let Some(icon) = self.user.icon.take() {
            cx.drop_image(icon, None);
        }
        if let Some(edit) = &mut self.user.avatar
            && matches!(edit.phase, Phase::Choose)
        {
            edit.phase = Phase::DropTarget;
        }
        cx.notify();
        true
    }

    pub(super) fn refresh_avatar(&mut self, cx: &mut App) {
        self.user.clear_images(cx);
        self.load_current_avatar();
    }

    fn load_current_avatar(&mut self) {
        if self.user.icon.is_none()
            && let Status::Known(who) = self.host.borrow().account.status()
            && who.expires.is_some_and(|time| time > account::now())
        {
            self.user.icon = who.profile.and_then(|p| p.avatar.pixels()).and_then(image);
        }
    }

    fn avatar_current(&self) -> bool {
        let Some(edit) = &self.user.avatar else {
            return false;
        };
        let host = self.host.borrow();
        let Status::Known(who) = host.account.status() else {
            return false;
        };
        self.page == Page::Account
            && !self.ask_close
            && self.user.task.is_some()
            && self.user.epoch == guard::generation()
            && edit.matches(&who, &self.user.site, account::now())
    }

    fn avatar_focused(&self, w: &Window) -> bool {
        self.avatar_current()
            && w.is_window_active()
            && w.is_visible()
            && guard::Foreground::read(w).valid()
    }

    fn return_to_account(
        &mut self,
        notice: Option<&'static str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_avatar(cx);
        self.user.warning = notice;
        if w.is_window_active() {
            self.keys[AccountPage as usize].focus(w, cx);
        }
        cx.notify();
    }

    fn photo_error(&mut self, notice: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = &mut self.user.avatar {
            edit.take(cx);
            self.load_current_avatar();
            self.user.warning = Some(notice);
            self.keys[ChooseAvatar as usize].focus(w, cx);
            cx.notify();
        }
    }

    pub(super) fn poll_avatar(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.user.avatar.is_none() {
            return false;
        }
        if !self.avatar_current() {
            if self.user.drop_target() || self.user.selecting_avatar() {
                self.close_account(cx);
                return false;
            }
            self.return_to_account(Some(STALE), w, cx);
            return false;
        }
        let Some(edit) = &mut self.user.avatar else {
            return false;
        };
        if matches!(&edit.phase, Phase::Pending(file) if !file.fresh()) {
            self.reset_drop(Some(picker::EXPIRED), w, cx);
            return false;
        }
        if let Phase::Crop(draft) = &edit.phase
            && draft
                .frame
                .as_ref()
                .is_some_and(|f| f.painted.get() == Some(Err(())))
        {
            self.photo_error(FAILED, w, cx);
            return false;
        }
        let ready = edit.ready();
        if ready != edit.enabled {
            edit.enabled = ready;
            cx.notify();
        }
        !ready
            && matches!(
                edit.phase,
                Phase::Crop(_) | Phase::Removing(_) | Phase::Pending(_)
            )
    }

    pub(super) fn avatar_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if id == EditAvatar && self.user.avatar.is_none() {
            let mut host = self.host.borrow_mut();
            let Status::Known(who) = host.account.status() else {
                return;
            };
            let Some(profile) = who.profile else { return };
            if self.user.confirm.is_some()
                || self.user.editor.is_some()
                || !who.expires.is_some_and(|t| t > account::now())
                || self.user.site != who.site
                || profile.avatar.stamp == Stamp::Unknown
                || !guard::Foreground::read(w).valid()
            {
                return;
            }
            self.user.avatar = Some(EditSession {
                id: uuid::Uuid::new_v4(),
                uid: who.uid,
                revision: who.revision,
                previous: profile.avatar.stamp,
                start: Instant::now(),
                phase: Phase::Choose,
                work: None,
                enabled: false,
            });
            self.user.warning = None;
            host.account.message = None;
            self.keys[ChooseAvatar as usize].focus(w, cx);
            return;
        }
        if !self.avatar_focused(w) {
            return;
        }
        let Some(edit) = &mut self.user.avatar else {
            return;
        };
        match id {
            CancelAccount => {
                if matches!(edit.phase, Phase::Removing(_)) {
                    edit.take(cx);
                    self.keys[ChooseAvatar as usize].focus(w, cx);
                } else {
                    self.return_to_account(None, w, cx);
                }
            }
            ChooseAvatar if matches!(edit.phase, Phase::Pending(_)) => {
                self.continue_avatar(w, cx);
            }
            ChooseAvatar
                if matches!(&edit.phase, Phase::Choose | Phase::DropTarget)
                    || matches!(&edit.phase,Phase::Crop(draft) if !draft.applied) =>
            {
                self.choose_avatar(w, cx);
            }
            RemoveAvatar
                if matches!(edit.previous, Stamp::Set(_))
                    && matches!(edit.phase, Phase::Choose) =>
            {
                self.user.warning = None;
                edit.phase = Phase::Removing(Instant::now());
                self.keys[CancelAccount as usize].focus(w, cx);
            }
            ApplyAvatar | AdjustAvatar => {
                let ready = edit.enabled && edit.ready();
                if let Phase::Crop(draft) = &mut edit.phase
                    && ((id == ApplyAvatar && !draft.applied && ready)
                        || (id == AdjustAvatar && draft.applied))
                    && let Some(frame) = &draft.frame
                {
                    draft.applied = id == ApplyAvatar;
                    edit.enabled = false;
                    frame.painted.set(None);
                    self.keys[if draft.applied {
                        AdjustAvatar
                    } else {
                        ResetAvatar
                    } as usize]
                        .focus(w, cx);
                }
            }
            ConfirmAccount if edit.ready() && edit.enabled => {
                self.save_avatar(w, cx);
            }
            ZoomInAvatar | ZoomOutAvatar | ResetAvatar | RotateAvatar => {
                self.crop_action(id, w, cx)
            }
            _ => {}
        }
    }

    fn save_avatar(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.borrow();
        let Status::Known(who) = host.account.status() else {
            return;
        };
        let Some(profile) = who.profile else { return };
        let Some(edit) = &mut self.user.avatar else {
            return;
        };
        if Operation::Edit.seconds(who.site) > 0
            || Operation::Me.seconds(who.site) > 0
            || !edit.same(profile)
            || !edit.ready()
            || !edit.enabled
        {
            return;
        }
        let confirmed = match &edit.phase {
            Phase::Removing(_) => None,
            Phase::Crop(draft) if draft.applied => {
                let Some(approved) = edit.take(cx).and_then(Preview::confirm) else {
                    drop(host);
                    self.photo_error(FAILED, w, cx);
                    return;
                };
                Some(approved)
            }
            _ => return,
        };
        let change = Edit::avatar(profile, confirmed);
        let site = who.site.to_owned();
        drop(host);
        match change {
            Ok(change) => self.run_account(Action::EditProfile { site, change }, w, cx),
            Err(EditError::Unchanged) => self.photo_error("头像没有变化。", w, cx),
            Err(_) => self.return_to_account(Some(STALE), w, cx),
        }
    }
}
