//! Window-local rehearsal only. A selection cannot authorize the resident,
//! read the desktop or retain the result of a previous scenario.
use super::{AppMode, Preview, Scope, Skip, evaluate, valid_rules};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Base,
    App,
    Title,
    Screen,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Condition {
    #[default]
    Normal,
    Locked,
    Retry,
}

#[derive(Default)]
pub struct Trial {
    base: bool,
    optional: Scope,
}

pub struct ResultView {
    pub example: Preview,
    pub reason: &'static str,
}

impl Trial {
    pub fn selected(&self, item: Item) -> bool {
        match item {
            Item::Base => self.base,
            Item::App => self.optional.app == AppMode::Name,
            Item::Title => self.optional.app == AppMode::WithTitle,
            Item::Screen => self.optional.screen,
        }
    }

    pub fn set(&mut self, item: Item, on: bool) {
        match item {
            Item::Base if !on => *self = Self::default(),
            Item::Base => self.base = true,
            Item::App | Item::Title if self.base && self.selected(item) != on => {
                self.optional.toggle_app(if item == Item::App {
                    AppMode::Name
                } else {
                    AppMode::WithTitle
                });
            }
            Item::App | Item::Title => (),
            Item::Screen => self.optional.screen = self.base && on,
        }
    }

    pub fn show(&self, scene: usize, condition: Condition, rules: &[String]) -> ResultView {
        let skipped = |label, reason| ResultView {
            example: Preview {
                app: if self.optional.app != AppMode::Off {
                    label
                } else {
                    Skip::Off.label()
                },
                screen: if self.optional.screen {
                    label
                } else {
                    Skip::Off.label()
                },
                cells: None,
            },
            reason,
        };
        if !self.optional.any() {
            return skipped(
                Skip::Off.label(),
                if self.base {
                    "仅设备状态，无需识别前台窗口。"
                } else {
                    "先选设备状态，再试算应用、标题与保护图。"
                },
            );
        }
        match condition {
            Condition::Locked => {
                return skipped("锁屏跳过", "锁屏时不读取前台程序、标题或主屏画面。");
            }
            Condition::Retry => return skipped("重连跳过", "重连首轮只附带设备状态。"),
            Condition::Normal => (),
        }

        let choice = evaluate(scene, self.optional.app, self.optional.screen, rules);
        let reason = match (&choice.app, &choice.screen) {
            (Err(Skip::Excluded), _) | (_, Err(Skip::Excluded)) => {
                "前台程序在排除名单中，应用、标题和保护图都跳过。"
            }
            (Err(Skip::NoCaption), Ok(_)) => "窗口没有有效标题，仍可附带保护图。",
            (Err(Skip::NoCaption), _) => "窗口没有有效标题，跳过应用与标题。",
            (Ok(_), Err(Skip::Unavailable)) if self.selected(Item::App) => {
                "保护图处理失败，只附带程序名。"
            }
            (Ok(_), Err(Skip::Unavailable)) => "保护图处理失败，保留应用与标题。",
            (Err(Skip::Unavailable), _) | (_, Err(Skip::Unavailable)) if !valid_rules(rules) => {
                "排除名单无效，应用、标题和保护图都跳过。"
            }
            (Err(Skip::Unavailable), _) | (_, Err(Skip::Unavailable)) => {
                "无法核对前台程序，应用、标题和保护图都跳过。"
            }
            (Ok(_), Ok(_)) if self.selected(Item::App) => "可附带程序名和主屏色块图，不读取标题。",
            (Ok(_), _) if self.selected(Item::App) => "只附带前台程序名，不读取窗口标题。",
            (Ok(_), Ok(_)) => "可附带应用、标题和主屏色块图。",
            (Ok(_), _) => "可附带应用与标题，不生成保护图。",
            _ => "只用前台程序名核对名单，不读取标题。",
        };
        ResultView {
            example: choice.into(),
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Condition::*, Item::*, Trial};

    #[test]
    fn optional_choices_require_base_and_withdrawal_leaves_no_stale_output() {
        let mut trial = Trial::default();
        trial.set(Title, true);
        trial.set(Screen, true);
        assert!(!trial.selected(Title) && !trial.selected(Screen));
        trial.set(Base, true);
        trial.set(Title, true);
        trial.set(Screen, true);
        let both = trial.show(0, Normal, &[]).example;
        assert!(both.cells.is_some());
        assert_eq!(both.app, "夜航计划.txt · 编辑器");
        trial.set(Title, false);
        let only_image = trial.show(0, Normal, &[]).example;
        assert_eq!(only_image.app, "未开启");
        assert_eq!(only_image.cells, both.cells);
        trial.set(Title, true);
        trial.set(Screen, false);
        let only_title = trial.show(0, Normal, &[]).example;
        assert_eq!(only_title.app, both.app);
        assert!(only_title.cells.is_none());
        trial.set(Screen, true);
        trial.set(Base, false);
        trial.set(Base, true);
        assert!(!trial.selected(Title) && !trial.selected(Screen));
        assert!(trial.show(0, Normal, &[]).example.cells.is_none());
    }

    #[test]
    fn choosing_name_clears_caption_and_respects_exclusion_even_without_a_title() {
        let mut trial = Trial::default();
        trial.set(App, true);
        assert!(!trial.selected(App));
        trial.set(Base, true);
        trial.set(Title, true);
        trial.set(Screen, true);
        trial.set(App, true);
        assert!(!trial.selected(Title));
        trial.set(Title, false);
        let view = trial.show(2, Normal, &[]);
        assert_eq!(view.example.app, "Reader.exe");
        assert!(view.example.cells.is_some());
        assert!(view.reason.contains("不读取标题"));
        let excluded = trial.show(0, Normal, &["editor.EXE".into()]);
        assert_eq!(excluded.example.app, "已排除");
        assert!(excluded.example.cells.is_none());
        for condition in [Locked, Retry] {
            let result = trial.show(0, condition, &[]);
            assert!(result.example.app.contains("跳过"));
            assert!(result.example.cells.is_none());
        }
        trial.set(Title, true);
        assert!(!trial.selected(App));
        trial.set(App, true);
        trial.set(Base, false);
        trial.set(Base, true);
        assert!(!trial.selected(App));
    }

    #[test]
    fn blocked_rounds_preserve_switches_but_never_display_prior_material() {
        let mut trial = Trial::default();
        trial.set(Base, true);
        trial.set(Screen, true);
        for condition in [Locked, Retry] {
            let view = trial.show(0, condition, &[]);
            assert_eq!(view.example.app, "未开启");
            assert!(view.example.cells.is_none());
            assert!(trial.selected(Screen));
        }
        trial.set(Title, true);
        let rules = ["notes.EXE".into()];
        let blocked = trial.show(1, Normal, &rules);
        assert!(blocked.reason.contains("排除名单"));
        assert_eq!(blocked.example.app, "已排除");
        assert!(blocked.example.cells.is_none());
        let reading = trial.show(2, Normal, &rules);
        assert!(reading.example.cells.is_some());
        assert!(reading.reason.contains("没有有效标题"));
        let unknown = trial.show(3, Normal, &rules);
        assert!(unknown.reason.contains("无法核对"));
        assert!(unknown.example.cells.is_none());
        let invalid = trial.show(0, Normal, &["*".into()]);
        assert!(invalid.reason.contains("名单无效"));
        assert!(invalid.example.cells.is_none());
    }
}
