//! Account-only follow and rule changes. Never enroll an activity agent.
use super::{
    Access, Activity, AtomicBool, Error, Follow, Problem, Raw, Request, app_key, array, label,
    object, visible,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use zeroize::Zeroizing;

mod wire;

#[derive(Clone, PartialEq, Eq)]
pub struct Id(Zeroizing<String>);

impl Id {
    pub(super) fn parse(value: &str) -> Result<Self, Problem> {
        if !(1..=128).contains(&value.len())
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Problem::Invalid);
        }
        Ok(Self(Zeroizing::new(value.to_owned())))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub uid: i32,
    pub name: Zeroizing<String>,
    pub relation: Option<Id>,
}

impl Target {
    pub fn followed(row: &Follow) -> Option<Self> {
        Some(Self {
            uid: row.uid,
            name: row.name.clone(),
            relation: Some(row.relation.clone()?),
        })
    }

    fn id(&self) -> Result<&str, Problem> {
        self.relation
            .as_ref()
            .map(|id| id.0.as_str())
            .ok_or(Problem::Changed)
    }

    fn current<'a>(&self, rows: &'a [Follow]) -> Result<&'a Follow, Problem> {
        let row = rows
            .iter()
            .find(|r| r.uid == self.uid)
            .ok_or(Problem::Changed)?;
        if self.relation.is_none() || self.relation != row.relation || self.name != row.name {
            return Err(Problem::Changed);
        }
        Ok(row)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Rule {
    id: Id,
    pub enabled: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Application {
    pub key: Zeroizing<String>,
    pub name: Zeroizing<String>,
    pub rule: Option<Rule>,
}

pub struct Catalog {
    pub owner: Target,
    pub apps: Vec<Application>,
}

pub enum Query {
    Name(Zeroizing<String>),
    Uid(i32),
}

impl Query {
    pub fn new(input: &str, by_id: bool, own: i32) -> Result<Self, &'static str> {
        let input = input.trim();
        if by_id {
            let uid = input
                .parse::<i32>()
                .ok()
                .filter(|n| *n > 0 && input.bytes().all(|b| b.is_ascii_digit()))
                .ok_or("请输入有效的 UID。")?;
            if uid == own {
                return Err("不能关注自己。");
            }
            Ok(Self::Uid(uid))
        } else if !visible(input, 128) {
            Err("请输入要查找的用户名。")
        } else {
            Ok(Self::Name(Zeroizing::new(input.to_string())))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RuleChange {
    Add,
    Pause,
    Resume,
    Remove,
}

#[derive(Clone)]
pub enum Change {
    Follow(Target),
    Unfollow(Target),
    Rule(Target, Application, RuleChange),
    Block(Target, Source),
    Unblock(Target),
}

impl Change {
    pub fn target(&self) -> &Target {
        match self {
            Self::Follow(t)
            | Self::Unfollow(t)
            | Self::Rule(t, ..)
            | Self::Block(t, _)
            | Self::Unblock(t) => t,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum People {
    Followers,
    Blocked,
}

#[derive(Clone, Copy)]
pub enum Source {
    Search,
    Following,
    Follower,
}

pub enum Task {
    People(People),
    Lookup(Query),
    Applications(Target),
    Confirm(Change),
}

pub enum View {
    Matches(Vec<Target>),
    People(People, Vec<Target>, Option<&'static str>),
    Applications(Catalog, Option<&'static str>),
    Updated(Vec<Follow>, &'static str),
}

pub type Delivery = Result<View, Problem>;

pub(in crate::protocol) enum Call<'a> {
    Search(&'a Query),
    People(People),
    Block(i32),
    Unblock(i32),
    Catalog(i32),
    Rules(&'a str),
    Follow(i32),
    Unfollow(&'a str),
    Add(&'a str, &'a str),
    Toggle(&'a str, bool),
    Remove(&'a str),
}

impl Call<'_> {
    pub(in crate::protocol) fn writes(&self) -> bool {
        !matches!(
            self,
            Self::Search(_) | Self::Catalog(_) | Self::Rules(_) | Self::People(_)
        )
    }
}

pub(in crate::protocol) struct Response {
    pub status: u16,
    pub body: Zeroizing<Vec<u8>>,
}

struct Session<'a, F> {
    access: &'a Access,
    stop: &'a AtomicBool,
    current: F,
    sent: bool,
}

impl Access {
    pub fn manage(&self, task: Task, stop: &AtomicBool, current: impl Fn() -> bool) -> Delivery {
        let mut session = Session {
            access: self,
            stop,
            current,
            sent: false,
        };
        match session.run(task) {
            Err(Problem::Expired) if session.sent => Err(Problem::UnconfirmedExpired),
            Err(_) if session.sent => Err(Problem::Unconfirmed),
            result => result,
        }
    }
}

impl<F: Fn() -> bool> Session<'_, F> {
    fn request(&mut self, call: Call<'_>) -> Result<Response, Problem> {
        if !(self.current)() {
            return Err(Problem::Transport(Error::Cancelled));
        }
        let writes = call.writes();
        let response = Request::manage(
            &self.access.secret,
            &self.access.origin,
            &call,
            self.stop,
            || {
                if !(self.current)() {
                    return false;
                }
                self.sent |= writes;
                true
            },
        );
        if writes
            && matches!(
                response,
                Err(Problem::Transport(Error::Limited(_)) | Problem::Disabled)
            )
        {
            self.sent = false;
        }
        let response = response?;
        if writes
            && matches!(
                response.status,
                400 | 401 | 403 | 404 | 405 | 409 | 410 | 429
            )
        {
            self.sent = false;
        }
        Ok(response)
    }

    fn follows(&self) -> Result<Vec<Follow>, Problem> {
        self.access.follows(self.stop, &self.current)
    }

    fn catalog(&mut self, target: &Target) -> Result<Catalog, Problem> {
        let rows = self.follows()?;
        if matches!(target.current(&rows)?.activity, Activity::Private) {
            return Err(Problem::Forbidden);
        }
        let catalog = self.request(Call::Catalog(target.uid))?;
        let rules = self.request(Call::Rules(target.id()?))?;
        wire::catalog(target, catalog, rules)
    }

    fn people(&mut self, group: People) -> Result<Vec<Target>, Problem> {
        let response = self.request(Call::People(group))?;
        wire::people(response, group, self.access.uid)
    }

    fn block(&mut self, target: &Target, source: Source) -> Delivery {
        match source {
            Source::Search => {
                let query = Query::Uid(target.uid);
                let response = self.request(Call::Search(&query))?;
                let results = wire::search(response, &query, self.access.uid)?;
                if results.as_slice() != std::slice::from_ref(target) {
                    return Err(Problem::Changed);
                }
            }
            Source::Following => {
                target.current(&self.follows()?)?;
            }
            Source::Follower => {
                if !self.people(People::Followers)?.contains(target) {
                    return Err(Problem::Changed);
                }
            }
        }
        wire::blocked(self.request(Call::Block(target.uid))?, target)?;
        let blocked = self.people(People::Blocked)?;
        if !blocked
            .iter()
            .any(|row| row.uid == target.uid && row.name == target.name)
            || self.follows()?.iter().any(|row| row.uid == target.uid)
            || self
                .people(People::Followers)?
                .iter()
                .any(|row| row.uid == target.uid)
        {
            return Err(Problem::Changed);
        }
        Ok(View::People(
            People::Blocked,
            blocked,
            Some("已拉黑。双方不再互相关注。"),
        ))
    }

    fn unblock(&mut self, target: &Target) -> Delivery {
        if !self.people(People::Blocked)?.contains(target) {
            return Err(Problem::Changed);
        }
        wire::deleted(self.request(Call::Unblock(target.uid))?)?;
        let rows = self.people(People::Blocked)?;
        if rows.iter().any(|row| row.uid == target.uid) {
            return Err(Problem::Changed);
        }
        Ok(View::People(
            People::Blocked,
            rows,
            Some("已解除拉黑，原来的关注和提醒不会自动恢复。"),
        ))
    }

    fn run(&mut self, task: Task) -> Delivery {
        let change = match task {
            Task::People(group) => {
                return Ok(View::People(group, self.people(group)?, None));
            }
            Task::Lookup(query) => {
                let response = self.request(Call::Search(&query))?;
                return Ok(View::Matches(wire::search(
                    response,
                    &query,
                    self.access.uid,
                )?));
            }
            Task::Applications(target) => {
                if target.uid == self.access.uid {
                    return Err(Problem::Changed);
                }
                return Ok(View::Applications(self.catalog(&target)?, None));
            }
            Task::Confirm(change) => change,
        };
        let target = change.target();
        if target.uid == self.access.uid || target.uid <= 0 {
            return Err(Problem::Changed);
        }
        match &change {
            Change::Block(_, source) => self.block(target, *source),
            Change::Unblock(_) => self.unblock(target),
            Change::Follow(_) => {
                let query = Query::Uid(target.uid);
                let response = self.request(Call::Search(&query))?;
                let matches = wire::search(response, &query, self.access.uid)?;
                if target.relation.is_some() || matches.as_slice() != std::slice::from_ref(target) {
                    return Err(Problem::Changed);
                }
                let response = self.request(Call::Follow(target.uid))?;
                let relation = wire::created(response, target)?;
                let rows = self.follows()?;
                let confirmed = Target {
                    relation: Some(relation),
                    ..target.clone()
                };
                confirmed.current(&rows)?;
                Ok(View::Updated(rows, "已关注。"))
            }
            Change::Unfollow(_) => {
                target.current(&self.follows()?)?;
                wire::deleted(self.request(Call::Unfollow(target.id()?))?)?;
                let rows = self.follows()?;
                if rows
                    .iter()
                    .any(|r| r.uid == target.uid || r.relation == target.relation)
                {
                    return Err(Problem::Changed);
                }
                Ok(View::Updated(rows, "已取消关注。"))
            }
            Change::Rule(_, app, operation) => {
                if !self.catalog(target)?.apps.contains(app) {
                    return Err(Problem::Changed);
                }
                let (expected, message) = match (operation, &app.rule) {
                    (RuleChange::Add, None) => {
                        let response = self.request(Call::Add(target.id()?, &app.key))?;
                        let rule = wire::added(response, app)?;
                        (Some(rule), "已添加应用上线提醒。")
                    }
                    (RuleChange::Pause | RuleChange::Resume, Some(rule)) => {
                        let enabled = *operation == RuleChange::Resume;
                        if enabled == rule.enabled {
                            return Err(Problem::Changed);
                        }
                        wire::changed(self.request(Call::Toggle(&rule.id.0, enabled))?)?;
                        let status = if enabled {
                            "已恢复应用上线提醒。"
                        } else {
                            "已暂停应用上线提醒。"
                        };
                        (
                            Some(Rule {
                                id: rule.id.clone(),
                                enabled,
                            }),
                            status,
                        )
                    }
                    (RuleChange::Remove, Some(rule)) => {
                        wire::deleted(self.request(Call::Remove(&rule.id.0))?)?;
                        (None, "已移除应用上线提醒。")
                    }
                    _ => return Err(Problem::Changed),
                };
                let catalog = self.catalog(target)?;
                if !catalog
                    .apps
                    .iter()
                    .any(|a| a.key == app.key && a.rule == expected)
                {
                    return Err(Problem::Changed);
                }
                Ok(View::Applications(catalog, Some(message)))
            }
        }
    }
}
