//! What a person does at the media server with a password of their own, as that person, and what
//! others may have left on their account.

use reqwest::StatusCode;
use serde_json::Value;

use super::{normalised, succeeded, Dialect, MediaServer};
use crate::claiming::{Person, SignedIn};
use crate::locking::{Locking as _, Not};

/// The header Emby reads who is signing in from.
const EMBY_SIGNING_IN: &str = "X-Emby-Authorization";

/// The header Emby reads a session's token from.
const EMBY_TOKEN: &str = "X-Emby-Token";

/// What the service calls itself where it signs in as somebody.
const AS_THE_PERSON: &str = "lemonfiber-invitation";

impl MediaServer {
    /// `body` posted to `path` as somebody signed in with `token`, or as nobody yet.
    fn as_the_person(
        &self,
        path: &str,
        token: Option<&str>,
        body: &Value,
    ) -> Result<reqwest::RequestBuilder, Not> {
        let asked = self.client.post(self.at(path)?).json(body);
        let version = env!("CARGO_PKG_VERSION");
        let named = format!(
            "Client=\"{AS_THE_PERSON}\", Device=\"{AS_THE_PERSON}\", \
             DeviceId=\"{AS_THE_PERSON}\", Version=\"{version}\""
        );
        Ok(match (self.dialect, token) {
            (Dialect::Jellyfin, None) => {
                asked.header("Authorization", format!("MediaBrowser {named}"))
            }
            (Dialect::Jellyfin, Some(token)) => asked.header(
                "Authorization",
                format!("MediaBrowser {named}, Token=\"{token}\""),
            ),
            (Dialect::Emby, None) => asked.header(EMBY_SIGNING_IN, format!("Emby {named}")),
            (Dialect::Emby, Some(token)) => asked
                .header(EMBY_SIGNING_IN, format!("Emby {named}"))
                .header(EMBY_TOKEN, token),
        })
    }
}

impl Person for MediaServer {
    async fn sign_in(&self, name: &str, password: &str) -> Result<Option<SignedIn>, Not> {
        let who = serde_json::json!({ "Username": name, "Pw": password });
        let answer = self
            .as_the_person("/Users/AuthenticateByName", None, &who)?
            .send()
            .await
            .map_err(|_| Not::Answered)?;
        if answer.status() == StatusCode::UNAUTHORIZED {
            return Ok(None);
        }
        succeeded(&answer)?;
        let opened: Value = answer.json().await.map_err(|_| Not::Given)?;
        let said = |at: &str| {
            opened
                .pointer(at)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        match (said("/User/Id"), said("/AccessToken")) {
            (Some(account), Some(token)) => Ok(Some(SignedIn { account, token })),
            _ => Err(Not::Given),
        }
    }

    async fn choose(&self, signed: &SignedIn, current: &str, chosen: &str) -> Result<(), Not> {
        let path = format!("/Users/{}/Password", signed.account);
        let words = serde_json::json!({ "CurrentPw": current, "NewPw": chosen });
        let answer = self
            .as_the_person(&path, Some(&signed.token), &words)?
            .send()
            .await
            .map_err(|_| Not::Answered)?;
        succeeded(&answer)
    }

    async fn sign_out(&self, signed: SignedIn) -> Result<(), Not> {
        let answer = self
            .as_the_person("/Sessions/Logout", Some(&signed.token), &Value::Null)?
            .send()
            .await
            .map_err(|_| Not::Answered)?;
        succeeded(&answer)
    }

    fn leaves_sessions(&self) -> bool {
        self.dialect == Dialect::Emby
    }

    async fn sessions(&self, account: &str) -> Result<usize, Not> {
        let listed = self.get("/Sessions", &[]).await?.ok_or(Not::Given)?;
        let listed = listed.as_array().ok_or(Not::Given)?;
        let whose = |one: &&Value| {
            let user = one.get("UserId").and_then(Value::as_str);
            user.map(normalised) == Some(normalised(account))
        };
        Ok(listed.iter().filter(whose).count())
    }

    async fn let_in(&self, account: &str) -> Result<(), Not> {
        let locked = self.read(account).await?.filter(|one| {
            !one.administrator && !one.disabled && self.dialect.is_locked(&one.policy)
        });
        match locked.and_then(|one| self.dialect.opened(&one.policy, None)) {
            Some(policy) => self.rewrite(account, policy).await,
            None => Ok(()),
        }
    }
}
