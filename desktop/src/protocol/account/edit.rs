use super::*;
use crate::avatar::{Approved, Stamp};

#[derive(Debug, PartialEq, Eq)]
pub enum EditError {
    Username,
    Email,
    Unchanged,
    Incomplete,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    Preflight(Fault),
    Write(Fault),
    Readback(Fault),
}

pub struct Edit {
    uid: i32,
    username: Option<Field>,
    email: Option<Field>,
    avatar: Option<AvatarChange>,
}

struct Field {
    before: Zeroizing<String>,
    after: Zeroizing<String>,
}

impl Field {
    fn changed(before: &str, after: Zeroizing<String>) -> Option<Self> {
        (before != after.as_str()).then(|| Self {
            before: Zeroizing::new(before.to_owned()),
            after,
        })
    }
}

struct AvatarChange {
    previous: Stamp,
    replacement: Option<Approved>,
}

fn valid_email(value: &str) -> bool {
    if !visible(value, 320) || value.chars().count() > 191 || value.chars().any(char::is_whitespace)
    {
        return false;
    }
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && domain.split('.').all(|s| !s.is_empty())
}

impl Edit {
    pub fn new(
        before: &Profile,
        username: Zeroizing<String>,
        email: Zeroizing<String>,
    ) -> Result<Self, EditError> {
        if !before.email_known {
            return Err(EditError::Incomplete);
        }
        let username = Field::changed(&before.username, username);
        let email = Field::changed(before.email.as_deref().unwrap_or_default(), email);
        if username
            .as_ref()
            .is_some_and(|s| !super::super::valid_registration_name(&s.after))
        {
            return Err(EditError::Username);
        }
        if email
            .as_ref()
            .is_some_and(|s| !s.after.is_empty() && !valid_email(&s.after))
        {
            return Err(EditError::Email);
        }
        if username.is_none() && email.is_none() {
            return Err(EditError::Unchanged);
        }
        Ok(Self {
            uid: before.id,
            username,
            email,
            avatar: None,
        })
    }

    pub fn avatar(before: &Profile, replacement: Option<Approved>) -> Result<Self, EditError> {
        let previous = before.avatar.stamp;
        if previous == Stamp::Unknown {
            return Err(EditError::Incomplete);
        }
        if replacement
            .as_ref()
            .map_or(Stamp::Empty, |p| Stamp::value(p.as_data_url()))
            == previous
        {
            return Err(EditError::Unchanged);
        }
        Ok(Self {
            uid: before.id,
            username: None,
            email: None,
            avatar: Some(AvatarChange {
                previous,
                replacement,
            }),
        })
    }

    pub fn avatar_result(&self) -> Option<&'static str> {
        self.avatar.as_ref().map(|change| {
            if change.replacement.is_some() {
                "头像已保存。"
            } else {
                "头像已移除。已缓存的头像可能稍后才会更新。"
            }
        })
    }

    pub fn clears_email(&self) -> bool {
        self.email.as_ref().is_some_and(|s| s.after.is_empty())
    }

    // The service does not offer conditional writes. Check only the fields
    // being replaced and leave unrelated edits from other clients intact.
    pub(super) fn unchanged_since_review(&self, current: &Profile) -> bool {
        current.id == self.uid
            && self
                .username
                .as_ref()
                .is_none_or(|s| *s.before == current.username)
            && self.email.as_ref().is_none_or(|s| {
                current.email_known
                    && current.email.as_deref()
                        == (!s.before.is_empty()).then_some(s.before.as_str())
            })
            && self
                .avatar
                .as_ref()
                .is_none_or(|a| a.previous == current.avatar.stamp)
    }

    fn matches(&self, current: &Profile) -> bool {
        if let Some(change) = &self.avatar {
            let expected = change
                .replacement
                .as_ref()
                .map_or(Stamp::Empty, |p| Stamp::value(p.as_data_url()));
            return current.id == self.uid && current.avatar.stamp == expected;
        }
        current.id == self.uid
            && current.email_known
            && self
                .username
                .as_ref()
                .is_none_or(|s| *s.after == current.username)
            && self.email.as_ref().is_none_or(|s| {
                current.email.as_deref() == (!s.after.is_empty()).then_some(s.after.as_str())
            })
    }
}

impl Access {
    pub fn save_profile(
        &self,
        change: &Edit,
        stop: &AtomicBool,
        dispatch: impl Fn() -> bool,
    ) -> Result<Profile, SaveError> {
        use SaveError::{Preflight, Readback, Write};
        if self.uid != change.uid {
            return Err(Write(Fault::NotSent(Error::Invalid)));
        }
        if let Some(reason) = Operation::Me.cooldown().limited(&self.origin) {
            return Err(Preflight(Fault::NotSent(reason)));
        }
        let current = self.me(stop, &dispatch).map_err(Preflight)?;
        if !change.unchanged_since_review(&current) {
            return Err(Preflight(Fault::NotSent(Error::Conflict)));
        }
        let route = if let Some(avatar) = &change.avatar {
            Request::EditAvatar {
                access: &self.secret,
                avatar: avatar
                    .replacement
                    .as_ref()
                    .map_or("", Approved::as_data_url),
            }
        } else {
            Request::EditProfile {
                access: &self.secret,
                username: change.username.as_ref().map(|s| s.after.as_str()),
                email: change.email.as_ref().map(|s| s.after.as_str()),
            }
        };
        let mut reply =
            request(route, &self.origin, stop, &dispatch).map_err(|fault| match fault {
                Fault::Rejected(Refusal::NameTaken) if change.username.is_none() => Write(UNKNOWN),
                Fault::Rejected(Refusal::EmailTaken)
                    if change.email.is_none() || change.clears_email() =>
                {
                    Write(UNKNOWN)
                }
                _ => Write(fault),
            })?;
        if reply.as_object().is_none_or(|v| v.len() != 3)
            || reply["message"] != "个人信息已更新"
            || !change.matches(&profile(&mut reply, Some(self.uid)).map_err(Write)?)
        {
            return Err(Write(UNKNOWN));
        }
        let latest = self.me(stop, dispatch).map_err(Readback)?;
        if !change.matches(&latest) {
            return Err(Readback(UNKNOWN));
        }
        Ok(latest)
    }
}
