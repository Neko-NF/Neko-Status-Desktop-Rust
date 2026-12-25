//! A startup choice must still match the same device, local approval and
//! current privacy settings at each collection and dispatch boundary.
use super::*;
use crate::vault::startup::Ticket;

#[derive(Clone)]
pub(super) struct Resume {
    ticket: Arc<Mutex<Ticket>>,
    device_id: i32,
    window: guard::Foreground,
    area: guard::PaintedArea,
}

impl Resume {
    pub(super) fn new(
        ticket: Ticket,
        device_id: i32,
        window: guard::Foreground,
        area: guard::PaintedArea,
    ) -> Self {
        Self {
            ticket: Arc::new(Mutex::new(ticket)),
            device_id,
            window,
            area,
        }
    }

    pub(super) fn device_id(&self) -> i32 {
        self.device_id
    }

    pub(super) fn current(&self, vault: &Vault) -> bool {
        self.ticket.lock().is_ok_and(|t| vault.startup_current(&t))
    }
}

impl Grant {
    pub(super) fn remembered_current(&self) -> bool {
        self.startup
            .as_ref()
            .is_none_or(|resume| self.vault.lock().is_ok_and(|vault| resume.current(&vault)))
    }

    pub(super) fn first_automatic(&self) -> bool {
        self.startup.is_some() && !self.dispatched.load(Ordering::Acquire)
    }

    pub(super) fn startup_visible(&self) -> bool {
        self.dispatched.load(Ordering::Acquire)
            || self.startup.as_ref().is_none_or(|resume| {
                privacy::manual::trigger::preview_allowed(resume.window)
                    && guard::screen_on()
                    && resume.area.fits(resume.window)
            })
    }

    // Ledger::narrow has already stopped the previous worker. Nothing is
    // allowed to start under the reduced scope until this write completes.
    pub(super) fn narrow_startup(&self, remove: Withdrawal) -> bool {
        let Ok(mut vault) = self.vault.try_lock() else {
            return false;
        };
        if let Some(resume) = &self.startup {
            let Ok(mut ticket) = resume.ticket.try_lock() else {
                return false;
            };
            let Ok(next) = vault.narrow_startup(&ticket, remove) else {
                return false;
            };
            *ticket = next;
            true
        } else {
            match vault.startup() {
                Ok(Some(t)) => vault.narrow_startup(&t, remove).is_ok(),
                Ok(None) => true,
                Err(_) => false,
            }
        }
    }

    pub(super) fn validate_device(
        self: &Arc<Self>,
        state: &Mutex<Ledger>,
        checked: impl FnOnce() -> bool,
    ) -> Result<(), Error> {
        let Some(resume) = &self.startup else {
            return protocol::validate(&self.origin, &self.key, &self.stop, checked);
        };
        let result = protocol::bound::validate(&self.origin, &self.key, &self.stop, checked)
            .and_then(|id| {
                (id == resume.device_id)
                    .then_some(())
                    .ok_or(Error::Conflict)
            });
        if let Err(reason) = &result {
            // Lock only after the request. Never let a late result affect a
            // different grant. Unknown binding never enters automatic retry.
            let unsafe_binding = matches!(
                reason,
                Error::Unconfirmed
                    | Error::Invalid
                    | Error::Identity
                    | Error::Rejected
                    | Error::Conflict
            );
            if unsafe_binding || !self.dispatched.load(Ordering::Acquire) {
                let mut ledger = lock(state);
                if ledger.current(self) {
                    ledger.finish(result.map(|_| ImageStatus::None));
                    ledger.halt(Stage::Blocked(if unsafe_binding {
                        "设备绑定未确认。未发送本次状态，请核对设备。"
                    } else if matches!(reason, Error::Limited(_)) {
                        "验证过于频繁，未启动上报。请稍后手动上报。"
                    } else {
                        "未能完成启动验证，请检查连接后手动上报。"
                    }));
                }
            }
        }
        result
    }
}
