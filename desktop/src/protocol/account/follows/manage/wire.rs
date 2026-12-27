use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Success<'a> {
    success: bool,
    #[serde(borrow)]
    data: &'a Raw,
}

fn data(response: &Response, expected: u16) -> Result<&Raw, Problem> {
    if response.status == 401 {
        return Err(super::super::decode(401, &response.body)
            .err()
            .unwrap_or(Problem::Invalid));
    }
    if response.status != expected {
        return Err(match response.status {
            400 | 409 => Problem::Conflict,
            403 => Problem::Forbidden,
            404 => Problem::Missing,
            405 | 410 => Problem::Unsupported,
            _ => Problem::Invalid,
        });
    }
    let raw = serde_json::from_slice::<&Raw>(&response.body).map_err(|_| Problem::Invalid)?;
    let reply: Success = object(raw)?;
    if !reply.success || !reply.data.get().starts_with('{') {
        return Err(Problem::Invalid);
    }
    Ok(reply.data)
}

pub(super) fn search(response: Response, query: &Query, own: i32) -> Result<Vec<Target>, Problem> {
    #[derive(Deserialize)]
    struct Search<'a> {
        #[serde(borrow)]
        users: &'a Raw,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct User<'a> {
        id: i32,
        #[serde(borrow)]
        username: &'a Raw,
        #[serde(borrow)]
        follow_id: &'a Raw,
    }
    let search: Search = object(data(&response, 200)?)?;
    let mut ids = HashSet::new();
    let mut results = Vec::new();
    for raw in array(search.users, 100)? {
        let user: User = object(raw)?;
        if user.id <= 0
            || !ids.insert(user.id)
            || matches!(query, Query::Uid(uid) if user.id != *uid)
        {
            return Err(Problem::Invalid);
        }
        if user.id == own {
            continue;
        }
        let relation = if user.follow_id.get() == "null" {
            None
        } else {
            let id: &str =
                serde_json::from_str(user.follow_id.get()).map_err(|_| Problem::Invalid)?;
            Some(Id::parse(id)?)
        };
        results.push(Target {
            uid: user.id,
            name: label(user.username)?,
            relation,
        });
    }
    Ok(results)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry<'a> {
    id: &'a str,
    app_key: &'a str,
    enabled: bool,
}

pub(super) fn catalog(
    target: &Target,
    catalog: Response,
    rules: Response,
) -> Result<Catalog, Problem> {
    #[derive(Deserialize)]
    struct Apps<'a> {
        #[serde(borrow)]
        apps: &'a Raw,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct App<'a> {
        app_key: &'a str,
        #[serde(borrow)]
        display_name: &'a Raw,
        is_hidden: bool,
    }
    #[derive(Deserialize)]
    struct Rules<'a> {
        #[serde(borrow)]
        rules: &'a Raw,
    }
    let list: Apps = object(data(&catalog, 200)?)?;
    let entries: Rules = object(data(&rules, 200)?)?;
    let mut by_app = HashMap::new();
    let mut ids = HashSet::new();
    for raw in array(entries.rules, 20)? {
        let rule: Entry = object(raw)?;
        if !ids.insert(rule.id)
            || !app_key(rule.app_key)
            || by_app
                .insert(
                    rule.app_key,
                    Rule {
                        id: Id::parse(rule.id)?,
                        enabled: rule.enabled,
                    },
                )
                .is_some()
        {
            return Err(Problem::Invalid);
        }
    }
    let mut apps = Vec::new();
    let mut keys = HashSet::new();
    for raw in array(list.apps, 100)? {
        let app: App = object(raw)?;
        if !app_key(app.app_key) || !keys.insert(app.app_key) {
            return Err(Problem::Invalid);
        }
        if !app.is_hidden {
            apps.push(Application {
                key: Zeroizing::new(app.app_key.to_string()),
                name: label(app.display_name)?,
                rule: by_app.remove(app.app_key),
            });
        }
    }
    apps.sort_by_key(|app| app.rule.is_none());
    Ok(Catalog {
        owner: target.clone(),
        apps,
    })
}

pub(super) fn created(response: Response, target: &Target) -> Result<Id, Problem> {
    #[derive(Deserialize)]
    struct Created<'a> {
        #[serde(borrow)]
        follow: &'a Raw,
    }
    #[derive(Deserialize)]
    struct Relation<'a> {
        id: &'a str,
        #[serde(borrow)]
        user: &'a Raw,
    }
    #[derive(Deserialize)]
    struct User<'a> {
        id: i32,
        #[serde(borrow)]
        username: &'a Raw,
    }
    let created: Created = object(data(&response, 201)?)?;
    let relation: Relation = object(created.follow)?;
    let user: User = object(relation.user)?;
    if user.id != target.uid || label(user.username)? != target.name {
        return Err(Problem::Invalid);
    }
    Id::parse(relation.id)
}

pub(super) fn added(response: Response, app: &Application) -> Result<Rule, Problem> {
    #[derive(Deserialize)]
    struct Added<'a> {
        #[serde(borrow)]
        rule: &'a Raw,
    }
    let added: Added = object(data(&response, 201)?)?;
    let rule: Entry = object(added.rule)?;
    if !rule.enabled || rule.app_key != app.key.as_str() {
        return Err(Problem::Invalid);
    }
    Ok(Rule {
        id: Id::parse(rule.id)?,
        enabled: true,
    })
}

pub(super) fn deleted(response: Response) -> Result<(), Problem> {
    #[derive(Deserialize)]
    struct Removed {
        deleted: bool,
    }
    let removed: Removed = object(data(&response, 200)?)?;
    removed.deleted.then_some(()).ok_or(Problem::Invalid)
}

pub(super) fn changed(response: Response) -> Result<(), Problem> {
    // The subsequent read of the same rule and relation determines the result.
    data(&response, 200).map(|_| ())
}

#[derive(Deserialize)]
struct Member<'a> {
    #[serde(borrow)]
    user: &'a Raw,
}

#[derive(Deserialize)]
struct Person<'a> {
    id: i32,
    #[serde(borrow)]
    username: &'a Raw,
}

fn person(raw: &Raw) -> Result<Target, Problem> {
    let member: Member = object(raw)?;
    let user: Person = object(member.user)?;
    if user.id <= 0 {
        return Err(Problem::Invalid);
    }
    // A follower's relationship points in the opposite direction. Never
    // offer that ID as the current account's own follow or reminder.
    Ok(Target {
        uid: user.id,
        name: label(user.username)?,
        relation: None,
    })
}

pub(super) fn people(response: Response, group: People, own: i32) -> Result<Vec<Target>, Problem> {
    #[derive(Deserialize)]
    struct Followers<'a> {
        #[serde(borrow)]
        followers: &'a Raw,
    }
    #[derive(Deserialize)]
    struct Blocks<'a> {
        #[serde(borrow)]
        blocks: &'a Raw,
    }
    let raw = data(&response, 200)?;
    let list = match group {
        People::Followers => object::<Followers>(raw)?.followers,
        People::Blocked => object::<Blocks>(raw)?.blocks,
    };
    let mut ids = HashSet::new();
    let mut people = Vec::new();
    for raw in array(list, 4096)? {
        let target = person(raw)?;
        if target.uid == own || !ids.insert(target.uid) {
            return Err(Problem::Invalid);
        }
        people.push(target);
    }
    Ok(people)
}

pub(super) fn blocked(response: Response, target: &Target) -> Result<(), Problem> {
    #[derive(Deserialize)]
    struct Created<'a> {
        #[serde(borrow)]
        block: &'a Raw,
    }
    let created: Created = object(data(&response, 201)?)?;
    let blocked = person(created.block)?;
    if target.uid != blocked.uid || target.name != blocked.name {
        return Err(Problem::Invalid);
    }
    Ok(())
}
