//! What the service has on record, read together for one answer or one look.

use std::path::Path;

use super::{now, Service};
use crate::claiming::Recording;
use crate::formats::claim::{Claim, Claims};
use crate::formats::decline::{File, Lapses, Refusals, Table};
use crate::formats::ending::{Ending, Endings};
use crate::formats::lock::Locks;
use crate::formats::waiting::{Settling, Waiting};
use crate::formats::{TokenHash, Unreadable};
use crate::locking::Keeping;
use crate::waiting::Noting;

/// The configuration directory, as the place every record is kept.
pub(super) struct Records<'a>(pub(super) &'a Path);

impl Records<'_> {
    /// The account that waits under `token` recorded as signed in to by this service
    /// at `last_in`, and as one whose person `chose` a password and is waited for, where they
    /// did or may have. Where that was seen, or a media server that undoes no change says so, it is
    /// `theirs`, and a one-time code that ended there is none any more. Nothing where the record of waiting accounts cannot be
    /// read.
    pub(super) async fn entered(
        &self,
        token: &TokenHash,
        last_in: Option<u64>,
        (chose, theirs): (Option<Settling>, bool),
    ) -> Result<bool, Unreadable> {
        let mut waiting = self.waiting().await?.entered(token, last_in);
        if theirs {
            waiting = waiting.theirs(token);
        }
        let waiting = match chose {
            Some(settling) => waiting.chosen(settling),
            None => waiting,
        };
        Ok(self.note(&waiting).await)
    }

    /// The record `file` as `parse` reads it: what it holds, nothing where it has not been
    /// written, or why it cannot be read, whether as text or as a record.
    pub(super) async fn read<T: Default>(
        &self,
        file: File,
        parse: fn(&str) -> Result<T, Unreadable>,
    ) -> Result<T, Unreadable> {
        match crate::holding::kept_in(self.0, file.name()).await {
            Ok(Some(text)) => parse(&text),
            Ok(None) => Ok(T::default()),
            Err(error) => Err(Unreadable {
                file: file.name(),
                why: error.to_string(),
            }),
        }
    }

    /// Write `text` to the record `file`, whole and readable by the service's own user alone.
    pub(super) async fn write(&self, file: File, text: &str) -> bool {
        crate::holding::replaced(self.0, file.name(), text)
            .await
            .is_ok()
    }

    /// The core's table: none written holds no invitation.
    pub(super) async fn table(&self) -> Result<Table, Unreadable> {
        self.read(File::Table, Table::read).await
    }

    /// What was declined.
    pub(super) async fn refusals(&self) -> Result<Refusals, Unreadable> {
        self.read(File::Refusals, Refusals::read).await
    }

    /// What was taken back or left at the end of its window.
    pub(super) async fn lapses(&self) -> Result<Lapses, Unreadable> {
        self.read(File::Lapses, Lapses::read).await
    }

    /// Who chose a password, or began to.
    pub(super) async fn claims(&self) -> Result<Claims, Unreadable> {
        self.read(File::Claims, Claims::read).await
    }

    /// The accounts the media server locked for wrong passwords.
    pub(super) async fn locks(&self) -> Result<Locks, Unreadable> {
        self.read(File::Locks, Locks::read).await
    }

    /// The accounts whose invitation is open, and the one-time codes used.
    pub(super) async fn waiting(&self) -> Result<Waiting, Unreadable> {
        self.read(File::Waiting, Waiting::read).await
    }

    /// The accounts switched off to end every session of them.
    pub(super) async fn endings(&self) -> Result<Endings, Unreadable> {
        self.read(File::Endings, Endings::read).await
    }

    /// `endings` written, and whether that succeeded.
    pub(super) async fn note_endings(&self, endings: &Endings) -> bool {
        self.write(File::Endings, &endings.written()).await
    }
}

impl Service {
    /// `claim` kept as one whose password was seen to open the account, until it is on record.
    pub(super) async fn proves(&self, claim: Claim) {
        let mut proven = self.proven.lock().await;
        proven.retain(|one| one.token != claim.token);
        proven.push(claim);
    }

    /// Every claim seen to have been made recorded as finished, and whether that is so, where the
    /// caller holds the lock on what is recorded.
    pub(super) async fn finished(&self, records: &Records<'_>) -> bool {
        let mut proven = self.proven.lock().await;
        if proven.is_empty() {
            return true;
        }
        let Ok(claims) = records.claims().await else {
            return false;
        };
        let after = proven.iter().cloned().fold(claims.clone(), Claims::with);
        let recorded = |one: &Claim| claims.of(&one.token) == Some(one);
        if !proven.iter().all(recorded) && !records.record(&after).await {
            return false;
        }
        proven.clear();
        true
    }
}

impl Keeping for Records<'_> {
    async fn keep(&self, locks: &Locks) -> bool {
        self.write(File::Locks, &locks.written()).await
    }
}

impl Recording for Records<'_> {
    async fn record(&self, claims: &Claims) -> bool {
        self.write(File::Claims, &claims.written()).await
    }

    async fn switching_off(&self, account: &str, name: Option<&str>) -> bool {
        let Ok(endings) = self.endings().await else {
            return false;
        };
        let ending = Ending {
            account: account.to_owned(),
            name: name.map(str::to_owned),
            at: now(),
            left: false,
        };
        self.note_endings(&endings.with(ending)).await
    }

    async fn switched_on(&self, account: &str) {
        if let Ok(endings) = self.endings().await {
            let _ = self.note_endings(&endings.without(account)).await;
        }
    }
}

impl Noting for Records<'_> {
    async fn note(&self, waiting: &Waiting) -> bool {
        self.write(File::Waiting, &waiting.written()).await
    }
}
