use super::*;
use migration::Group;

impl Desktop {
    pub(super) fn import_groups(
        &self,
        panel: Div,
        review: &Review,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        if !matches!(review.source, Source::File(_)) {
            return panel;
        }
        let current = (self.prefs, self.interval);
        let available =
            migration::Selection::default().apply(current, (review.next, review.seconds));
        let p = self.ink;
        let opened = review.since;
        let mut groups = row().w_full().flex_wrap().gap(dp(14.));
        let mut visible = false;
        for (group, label, action) in [
            (Group::Theme, "主题与颜色", "导入主题与颜色"),
            (Group::Display, "字体、缩放与动效", "导入字体、缩放与动效"),
            (Group::Window, "窗口与启动页面", "导入窗口与启动页面"),
            (Group::Reporting, "上报间隔", "导入上报间隔"),
            (Group::Screenshots, "截图间隔", "导入截图间隔"),
            (Group::Notifications, "通知与勿扰", "导入通知与勿扰"),
        ] {
            if !group.differs(current, available) {
                continue;
            }
            visible = true;
            groups = groups.child(
                row().gap(dp(8.)).child(text(label, 14., p.text)).child(
                    toggle_switch(action, w)
                        .accessibility_label(action)
                        .checked(review.selection.includes(group))
                        .color(rgb(p.accent))
                        .on_change(cx.listener(move |s, checked: &bool, w, cx| {
                            if s.page == Page::Settings
                                && !s.ask_close
                                && w.is_visible()
                                && w.is_window_active()
                                && !s.host.borrow().snapshot().active
                                && let Some(r) = s.transfer.review.as_mut()
                                && r.since == opened
                                && matches!(r.source, Source::File(_))
                                && r.live()
                                && r.selection.includes(group) != *checked
                            {
                                r.selection.select(group, *checked);
                                r.changed = Some(Instant::now());
                                cx.notify();
                            }
                        })),
                ),
            );
        }
        panel.when(visible, |e| {
            e.child(bold("选择要导入的设置", 14., p.text)).child(groups)
        })
    }
}
