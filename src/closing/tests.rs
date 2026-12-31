use std::sync::Mutex;

use serde_json::{json, Value};

use super::{read_back, switched_off, Closed};
use crate::locking::Not;
use crate::media::{Account, By, Server, Silent};

/// A media server that answers yes to everything, and undoes the first `undoes` writes, each
/// `late` reads after it.
struct Fake {
    disabled: Mutex<bool>,
    administrator: bool,
    undoes: Mutex<usize>,
    late: usize,
    /// How many reads are left until the last write is undone.
    due: Mutex<Option<usize>>,
    silent: bool,
    writes: Mutex<usize>,
}

impl Fake {
    fn undoing(undoes: usize, late: usize) -> Self {
        Self {
            disabled: Mutex::new(false),
            administrator: false,
            undoes: Mutex::new(undoes),
            late,
            due: Mutex::new(None),
            silent: false,
            writes: Mutex::new(0),
        }
    }

    fn account(&self) -> Account {
        let disabled = self.disabled.lock().is_ok_and(|one| *one);
        Account {
            id: Some("8c7a".to_owned()),
            name: Some("ana".to_owned()),
            signed_in_by: By::Own,
            last_in: None,
            seen: false,
            administrator: self.administrator,
            disabled,
            policy: json!({"IsDisabled": disabled}),
        }
    }

    fn writes(&self) -> usize {
        self.writes.lock().map(|one| *one).unwrap_or_default()
    }

    async fn closes(&self) -> Closed {
        switched_off("8c7a", self.account(), self).await
    }
}

fn put<T>(held: &Mutex<T>, value: T) {
    if let Ok(mut held) = held.lock() {
        *held = value;
    }
}

impl Server for Fake {
    async fn account(&self, _id: &str) -> Result<Option<Account>, Silent> {
        if self.silent {
            return Err(Silent);
        }
        let due = self.due.lock().ok().and_then(|due| *due);
        if due == Some(0) {
            put(&self.disabled, false);
        }
        put(&self.due, due.and_then(|left| left.checked_sub(1)));
        Ok(Some(Self::account(self)))
    }

    async fn claimed_since(&self, _id: &str, _since: u64) -> Result<bool, Not> {
        Ok(false)
    }

    fn logs_by_account(&self) -> bool {
        true
    }

    async fn disable(&self, _id: &str, _policy: Value) -> Result<(), Silent> {
        put(&self.writes, self.writes() + 1);
        put(&self.disabled, true);
        let left = self.undoes.lock().map(|one| *one).unwrap_or_default();
        put(&self.due, (left > 0).then_some(self.late));
        put(&self.undoes, left.saturating_sub(1));
        Ok(())
    }

    async fn remove(&self, _id: &str) -> Result<(), Silent> {
        Ok(())
    }
}

/// The server says yes each time. An account that comes back on is switched off once more, also
/// where it does so only after it was read back once.
#[tokio::test(start_paused = true)]
async fn an_account_that_comes_back_on_is_switched_off_once_more() {
    for (undoes, late, writes, came) in [
        (0, 0, 1, Closed::Stands),
        (1, 0, 2, Closed::Stands),
        (1, 1, 2, Closed::Stands),
        (2, 0, 2, Closed::Open),
        (2, 1, 2, Closed::Open),
    ] {
        let server = Fake::undoing(undoes, late);

        assert_eq!(server.closes().await, came, "{undoes} {late}");
        assert_eq!(server.writes(), writes, "{undoes} {late}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_account_that_cannot_be_read_back_is_not_known_to_be_off() {
    let mut server = Fake::undoing(0, 0);
    server.silent = true;

    assert_eq!(server.closes().await, Closed::NotKnown);
    assert_eq!(server.writes(), 2);
}

#[tokio::test(start_paused = true)]
async fn an_account_made_an_administrator_meanwhile_is_not_written_again() {
    let mut server = Fake::undoing(2, 0);
    let before = server.account();
    server.administrator = true;

    assert_eq!(switched_off("8c7a", before, &server).await, Closed::Open);
    assert_eq!(server.writes(), 1);
}

/// One that was removed and is there all the same is not gone because it is off.
#[tokio::test(start_paused = true)]
async fn an_account_that_was_removed_has_to_be_gone() {
    let server = Fake::undoing(0, 0);
    put(&server.disabled, true);

    assert_eq!(read_back("8c7a", true, &server).await, Closed::Open);
    assert_eq!(read_back("8c7a", false, &server).await, Closed::Stands);
}
