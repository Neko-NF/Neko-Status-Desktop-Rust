use super::*;
use crate::protocol::account::follows::manage::{
    Application, Catalog, Change, Delivery, People, Query, RuleChange, Source, Target,
    Task as Request, View,
};
use gpui_kit::component::input::InputEvent;

mod directory;
mod render;
use directory::{BLOCKS, Directory};

pub(super) const SLOTS: [Intent; PER_PAGE] = [
    SelectPerson1,
    SelectPerson2,
    SelectPerson3,
    SelectPerson4,
    SelectPerson5,
];

const CONFIRM_DELAY: Duration = Duration::from_millis(600);

pub(super) enum Stage {
    Find {
        field: Entity<InputState>,
        by_id: bool,
        error: Option<&'static str>,
    },
    Waiting(mpsc::Receiver<Delivery>),
    Results(Vec<Target>),
    People(Directory),
    Safety {
        change: Change,
        since: Instant,
        previous: Box<Stage>,
        page: usize,
    },
    Person(Target),
    Apps(Catalog),
    Rule(Target, Application),
    Confirm(Change, Instant),
}

impl Stage {
    pub(super) fn scroll_step(&self, page: usize) -> usize {
        match self {
            Self::Find { .. } => 45,
            Self::Waiting(_) => 46,
            Self::Results(_) => 47 + page,
            Self::Person(_) => 68,
            Self::Apps(_) => 69 + page,
            Self::Rule(..) => 90,
            Self::Confirm(..) => 91,
            Self::Safety { .. } => 92,
            Self::People(_) => 93 + page,
        }
    }

    fn selected(&self, index: usize) -> Option<Self> {
        match self {
            Self::Results(users) => {
                let person = users.get(index)?.clone();
                Some(if person.relation.is_none() {
                    Self::Confirm(Change::Follow(person), Instant::now())
                } else {
                    Self::Person(person)
                })
            }
            Self::Apps(catalog) => {
                let app = catalog.apps.get(index)?.clone();
                let person = catalog.owner.clone();
                Some(if app.rule.is_none() {
                    Self::Confirm(Change::Rule(person, app, RuleChange::Add), Instant::now())
                } else {
                    Self::Rule(person, app)
                })
            }
            _ => None,
        }
    }
}

impl Panel {
    pub(crate) fn confirming_follow(&self) -> bool {
        matches!(
            self.follows.as_ref().map(|f| &f.contents),
            Some(Contents::Manage(Stage::Confirm(..) | Stage::Safety { .. }))
        )
    }

    pub(crate) fn follow_ready(&self) -> bool {
        matches!(self.follows.as_ref().map(|f| &f.contents),
            Some(Contents::Manage(Stage::Confirm(_, at) | Stage::Safety { since: at, .. })) if at.elapsed() >= CONFIRM_DELAY)
    }
}

impl Feed {
    pub(super) fn expires(&self) -> bool {
        matches!(
            self.contents,
            Contents::Loaded(_)
                | Contents::Manage(
                    Stage::Results(_)
                        | Stage::People(_)
                        | Stage::Safety { .. }
                        | Stage::Apps(_)
                        | Stage::Person(_)
                        | Stage::Rule(..)
                        | Stage::Confirm(..)
                )
        )
    }

    fn stage(&mut self, stage: Stage) {
        self.contents = Contents::Manage(stage);
        self.page = 0;
        self.notice = None;
        self.start = Instant::now();
        self.wall = SystemTime::now();
    }

    pub(super) fn accept(&mut self, result: Delivery, w: &mut Window, cx: &mut Context<Desktop>) {
        self.page = 0;
        self.notice = None;
        self.contents = match result {
            Err(issue) => Contents::Failed(issue),
            Ok(_) if !self.fresh() => Contents::Stale,
            Ok(View::Matches(rows)) => Contents::Manage(Stage::Results(rows)),
            Ok(View::People(group, rows, message)) => {
                self.notice = message;
                Contents::Manage(Stage::People(Directory::new(group, rows, w, cx)))
            }
            Ok(View::Applications(apps, message)) => {
                self.notice = message;
                Contents::Manage(Stage::Apps(apps))
            }
            Ok(View::Updated(rows, message)) => {
                self.notice = Some(message);
                Contents::Loaded(rows)
            }
        };
    }

    fn find(&mut self, by_id: bool, w: &mut Window, cx: &mut Context<Desktop>) {
        let hint = if by_id {
            "请输入 UID"
        } else {
            "请输入用户名"
        };
        let input = connection::field(hint, false, String::new(), w, cx);
        cx.subscribe_in(&input, w, |s, field, event: &InputEvent, w, cx| {
            let Some(Contents::Manage(Stage::Find {
                field: active,
                error,
                ..
            })) = s.user.follows.as_mut().map(|feed| &mut feed.contents)
            else {
                return;
            };
            if active != field || s.user.waiting {
                return;
            }
            match event {
                InputEvent::Change => {
                    *error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => s.account_action(SubmitUserSearch, w, cx),
                _ => {}
            }
        })
        .detach();
        input.update(cx, |input, cx| input.focus(w, cx));
        self.stage(Stage::Find {
            field: input,
            by_id,
            error: None,
        });
    }

    fn select(&self, slot: usize) -> Option<Stage> {
        let index = self.page * PER_PAGE + slot;
        match &self.contents {
            Contents::Loaded(rows) => Target::followed(rows.get(index)?).map(Stage::Person),
            Contents::Manage(stage) => stage.selected(index),
            _ => None,
        }
    }

    fn turn(&mut self, direction: Intent) -> Option<Intent> {
        let count = match &self.contents {
            Contents::Manage(Stage::Results(users)) => users.len(),
            Contents::Manage(Stage::People(list)) => list.len(),
            Contents::Manage(Stage::Apps(catalog)) => catalog.apps.len(),
            _ => return None,
        };
        let last = count.saturating_sub(1) / PER_PAGE;
        if direction == PreviousFollows && self.page > 0 {
            self.page -= 1;
            Some(if self.page == 0 {
                NextFollows
            } else {
                PreviousFollows
            })
        } else if direction == NextFollows && self.page < last {
            self.page += 1;
            Some(if self.page == last {
                PreviousFollows
            } else {
                NextFollows
            })
        } else {
            None
        }
    }
}

impl Desktop {
    pub(super) fn manage_follow(
        &mut self,
        id: Intent,
        limited: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(feed) = &mut self.user.follows else {
            return;
        };
        if feed.expires() && !feed.fresh() {
            self.expire_follows(w, cx);
            return;
        }
        if let Some(request) = feed.directory_request(id) {
            if !limited {
                let (tx, rx) = mpsc::channel();
                feed.stage(Stage::Waiting(rx));
                self.run_account(Action::Manage(request, tx), w, cx);
            }
            return;
        }
        if let Some(change) = feed.safety_change(id) {
            let page = feed.page;
            let Contents::Manage(previous) = std::mem::replace(&mut feed.contents, Contents::Stale)
            else {
                return;
            };
            feed.stage(Stage::Safety {
                change,
                since: Instant::now(),
                previous: Box::new(previous),
                page,
            });
            self.keys[CancelFollowChange as usize].focus(w, cx);
            cx.notify();
            return;
        }
        if id == FindUser
            || matches!(id, FindByUid | FindByName)
                && matches!(feed.contents, Contents::Manage(Stage::Find { .. }))
        {
            feed.find(id == FindByUid, w, cx);
            cx.notify();
            return;
        }
        if let Some(slot) = SLOTS.iter().position(|action| *action == id) {
            let Some(stage) = feed.select(slot) else {
                return;
            };
            let focus = match stage {
                Stage::Confirm(..) => CancelFollowChange,
                Stage::Person(_) => ShowFollowApps,
                Stage::Rule(..) => ToggleAppReminder,
                _ => return,
            };
            feed.stage(stage);
            self.keys[focus as usize].focus(w, cx);
            cx.notify();
            return;
        }
        if let Some(focus) = feed.turn(id) {
            self.keys[focus as usize].focus(w, cx);
            cx.notify();
            return;
        }
        let Contents::Manage(stage) = &mut feed.contents else {
            return;
        };
        let request = match (stage, id) {
            (
                Stage::Find {
                    field,
                    by_id,
                    error,
                },
                SubmitUserSearch,
            ) if !limited => match Query::new(&field.read(cx).value(), *by_id, feed.uid) {
                Ok(query) => Request::Lookup(query),
                Err(reason) => {
                    *error = Some(reason);
                    field.update(cx, |input, cx| input.focus(w, cx));
                    cx.notify();
                    return;
                }
            },
            (Stage::Person(target), ShowFollowApps) if !limited => {
                Request::Applications(target.clone())
            }
            (Stage::Person(target), StopFollowing) => {
                let change = Change::Unfollow(target.clone());
                feed.stage(Stage::Confirm(change, Instant::now()));
                self.keys[CancelFollowChange as usize].focus(w, cx);
                cx.notify();
                return;
            }
            (Stage::Rule(owner, app), ToggleAppReminder | RemoveAppReminder) => {
                let Some(rule) = &app.rule else { return };
                let action = if id == RemoveAppReminder {
                    RuleChange::Remove
                } else if rule.enabled {
                    RuleChange::Pause
                } else {
                    RuleChange::Resume
                };
                let change = Change::Rule(owner.clone(), app.clone(), action);
                feed.stage(Stage::Confirm(change, Instant::now()));
                self.keys[CancelFollowChange as usize].focus(w, cx);
                cx.notify();
                return;
            }
            (Stage::Safety { previous, page, .. }, CancelFollowChange) => {
                let saved = *page;
                let prior = std::mem::replace(&mut **previous, Stage::Results(Vec::new()));
                feed.stage(prior);
                feed.page = saved;
                self.keys[RefreshFollows as usize].focus(w, cx);
                cx.notify();
                return;
            }
            (Stage::Confirm(change, _), CancelFollowChange) => {
                if matches!(change, Change::Follow(_)) {
                    feed.find(false, w, cx);
                } else {
                    let person = change.target().clone();
                    feed.stage(Stage::Person(person));
                    self.keys[ShowFollowApps as usize].focus(w, cx);
                }
                cx.notify();
                return;
            }
            (
                Stage::Confirm(change, at)
                | Stage::Safety {
                    change, since: at, ..
                },
                SaveFollowChange,
            ) if !limited && at.elapsed() >= CONFIRM_DELAY => Request::Confirm(change.clone()),
            _ => return,
        };
        let (tx, rx) = mpsc::channel();
        feed.stage(Stage::Waiting(rx));
        self.run_account(Action::Manage(request, tx), w, cx);
    }
}
