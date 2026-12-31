//! The page an invitation's personal link opens, in the words the maintainer approved.
//!
//! It loads nothing and runs no script, so it reads the same on an old phone, with large text
//! and to a screen reader.

use crate::declining::Standing;
use crate::serving::PAGE;

/// The page's title, in every state.
const TITLE: &str = "Your invitation";

/// What stood in the way of a password somebody typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wrong {
    /// It has too few characters.
    Short,
    /// The two typed are not the same.
    Differ,
    /// The media server did not do it, and nothing changed.
    Unanswered,
}

/// The page that asks for a password.
pub(crate) struct Asked<'a> {
    /// The invitation's secret, as the address holds it.
    pub(crate) token: &'a str,
    /// Who the invitation is for.
    pub(crate) name: &'a str,
    /// The fewest characters a password may have.
    pub(crate) least: u32,
    /// Whether what is typed crosses the network encrypted.
    pub(crate) encrypted: bool,
    /// What stood in the way of the password typed just now.
    pub(crate) wrong: Option<Wrong>,
}

/// What the page says.
pub(crate) enum Said<'a> {
    /// That a password may be chosen.
    Asked(Asked<'a>),
    /// That the password of the account called this was set.
    Chosen(String),
    /// The same, and that a device signed in before that may still be.
    ChosenNotAlone(String),
    /// That it was set, and that the account is switched off now.
    ChosenOff(String),
    /// That it is not certain whether the password of the account called this was set.
    Unsure(String),
    /// That the password typed now was not set, and that the one chosen before counts, by whoever
    /// the account is called after.
    Earlier(String),
    /// Where the invitation stands, where it is not open.
    Standing(Standing),
    /// That nothing can be told now, whoever asks.
    Untold,
    /// That one address asked too often.
    Limited,
}

/// The whole page for what is `said`.
pub(crate) fn page(said: &Said<'_>) -> String {
    let (heading, body) = match said {
        Said::Asked(asked) => ("Choose your password", form(asked)),
        Said::Chosen(name) => ("Your password is set", chosen(name, "")),
        Said::ChosenNotAlone(name) => ("Your password is set", chosen(name, NOT_ALONE)),
        Said::ChosenOff(name) => (
            "Your password is set",
            format!(
                "<p>Your account is switched off right now, so nobody can sign in as \
                 <strong>{}</strong> yet. Tell whoever sent the invitation, and ask for a new \
                 one.</p>",
                escaped(name)
            ),
        ),
        Said::Unsure(name) => (
            "It is not certain that your password is set",
            format!(
                "<p>First try to sign in as <strong>{}</strong> with the password you just chose, \
                 at the address in your invitation.</p>\n\
                 <p>If that doesn't work, open your invitation again and type the same password \
                 once more. If that doesn't help either, ask whoever sent it.</p>",
                escaped(name)
            ),
        ),
        Said::Earlier(name) => (
            "This password was not set",
            format!(
                "<p>The password you chose before counts. Sign in as <strong>{}</strong> with \
                 that one, at the address in your invitation.</p>\n\
                 <p>If you no longer know it, or if you never chose one, tell whoever sent the \
                 invitation and ask for a new one.</p>",
                escaped(name)
            ),
        ),
        Said::Standing(standing) => stands(standing),
        Said::Untold => (
            "The house is not answering right now",
            paragraph("Try again in a moment. Nothing was changed."),
        ),
        Said::Limited => (
            "That was too often",
            paragraph("Wait a minute, then try again."),
        ),
    };
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{heading} - {TITLE}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n<main>\n\
         <h1>{heading}</h1>\n{body}\n</main>\n</body>\n</html>\n"
    )
}

/// What is said where a device that was signed in with the password from before may still be.
const NOT_ALONE: &str = "<p>A device that was signed in to your account before may still be. To \
                         sign it out, ask whoever sent the invitation for a new one and choose a \
                         password again.</p>\n";

/// What somebody called `name` does with the password they chose, `more` said with it.
fn chosen(name: &str, more: &str) -> String {
    format!(
        "<p>Sign in now as <strong>{}</strong> with the password you just chose, at the address in \
         your invitation.</p>\n\
         <p>If it says that your account is locked, wait a few minutes and try again. If that \
         doesn't help, ask whoever sent the invitation.</p>\n{more}\
         <p>You can close this page. This invitation is used now.</p>",
        escaped(name)
    )
}

/// The heading and the words for an invitation that stands as `standing`.
fn stands(standing: &Standing) -> (&'static str, String) {
    let (heading, words) = match standing {
        Standing::Open(_) | Standing::NoLongerOpen => (
            "This invitation is no longer open",
            "If you already chose a password, sign in with it at the address in your invitation. \
             If not, ask whoever sent the invitation for a new one.",
        ),
        Standing::Accepted => (
            "This invitation was used already",
            "If that was you, sign in with the password you chose, at the address in your \
             invitation. If that doesn't work, ask whoever sent it for a new one. If it wasn't \
             you, tell them.",
        ),
        Standing::Declined => (
            "You declined the invitation",
            "The account made for you can no longer be signed in to.",
        ),
        Standing::StillOpen => (
            "Your account is not closed yet",
            "You declined the invitation, but the account made for you can still be signed in to. \
             The house keeps trying to close it. Open your invitation again in a few minutes. If \
             it doesn't say then that it was declined, tell whoever sent it.",
        ),
        Standing::NotCertain => (
            "It is not certain that your account is closed",
            "You declined the invitation. Whether the account made for you can still be signed in \
             to is not known, and the house keeps trying to close it. Open your invitation again \
             in a few minutes. If it doesn't say then that it was declined, tell whoever sent it.",
        ),
        Standing::AlreadyDeclined => (
            "This invitation was declined",
            "If you changed your mind, ask whoever sent it for a new one.",
        ),
        Standing::Silent => (
            "The house is not answering right now",
            "Nothing was declined. Try again in a moment.",
        ),
        Standing::Refused => (
            "This invitation cannot be declined here",
            "Tell whoever sent it that you don't want the account.",
        ),
    };
    (heading, paragraph(words))
}

/// The form a password is chosen with, and the one that declines.
fn form(asked: &Asked<'_>) -> String {
    let name = escaped(asked.name);
    let action = PAGE.replace("{token}", &escaped(asked.token));
    let least = asked.least;
    let network = if asked.encrypted {
        "What you type on this page is sent encrypted."
    } else {
        "This page is not encrypted. Somebody listening in on this network could read what you \
         type, so choose a password you use nowhere else."
    };
    let (alert, invalid) = asked.wrong.map_or_else(Default::default, |wrong| {
        let (what, then) = match wrong {
            Wrong::Short => (
                "That password is too short.",
                format!("Choose one of at least {least} characters."),
            ),
            Wrong::Differ => (
                "These two passwords are not the same.",
                "Type them again.".to_owned(),
            ),
            Wrong::Unanswered => (
                "The house is not answering right now.",
                "Your password was not changed. Your invitation still stands. Try again in a \
                 moment."
                    .to_owned(),
            ),
        };
        let invalid = if wrong == Wrong::Unanswered {
            ""
        } else {
            " aria-invalid=\"true\""
        };
        (
            format!("<p class=\"wrong\" role=\"alert\"><strong>{what}</strong> {then}</p>\n"),
            invalid,
        )
    });
    format!(
        "{alert}<p>You were invited to watch films and series in this household. Choose a \
         password for your account. You will sign in with it from now on.</p>\n\
         <p class=\"network\">{network}</p>\n\
         <form method=\"post\" action=\"{action}/password\">\n\
         <label for=\"name\">Your name</label>\n\
         <input id=\"name\" type=\"text\" value=\"{name}\" autocomplete=\"username\" readonly>\n\
         <label for=\"password\">A new password</label>\n\
         <input id=\"password\" name=\"password\" type=\"password\" \
         autocomplete=\"new-password\" aria-describedby=\"length\"{invalid} required>\n\
         <p id=\"length\" class=\"small\">At least {least} characters. A few words in a row are \
         easy to remember.</p>\n\
         <label for=\"again\">The same password again</label>\n\
         <input id=\"again\" name=\"again\" type=\"password\" \
         autocomplete=\"new-password\"{invalid} required>\n\
         <p>You also use this name and password on your television.</p>\n\
         <button type=\"submit\">Choose this password</button>\n</form>\n\
         <section aria-labelledby=\"no\">\n<h2 id=\"no\">Don't want this?</h2>\n\
         <p>Declining closes this invitation and the account made for it. Whoever invited you \
         will see that you declined.</p>\n\
         <form method=\"post\" action=\"{action}/decline\">\
         <button type=\"submit\" class=\"quiet\">Decline the invitation</button></form>\n\
         </section>"
    )
}

/// One paragraph of text this service wrote.
fn paragraph(text: &str) -> String {
    format!("<p>{text}</p>")
}

/// `text` with every character HTML gives a meaning to written as an entity.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// The page's look: readable on a small phone and with large text, in either colour scheme.
const STYLE: &str = "\
:root{color-scheme:light dark;--line:#6b7280;--act:#1d4ed8;--on:#fff;--wrong:#b91c1c}\
@media (prefers-color-scheme:dark){:root{--line:#9ca3af;--act:#93c5fd;--on:#111827;\
--wrong:#fca5a5}}\
*{box-sizing:border-box}\
body{margin:0;padding:1.5rem 1rem 3rem;font:100%/1.5 system-ui,-apple-system,sans-serif;\
overflow-wrap:break-word}\
main{max-width:30rem;margin:0 auto}\
h1{font-size:1.6rem;line-height:1.25;margin:0 0 1rem}\
h2{font-size:1.15rem;margin:0 0 .5rem}\
label{display:block;font-weight:600;margin:1.25rem 0 .35rem}\
input,button{font:inherit;width:100%;min-height:3rem;border-radius:.5rem}\
input{padding:.6rem .75rem;border:1px solid #6b7280;border:1px solid var(--line);\
background:transparent;color:inherit}\
input[readonly]{border-style:dashed}\
input[aria-invalid]{border:2px solid #b91c1c;border:2px solid var(--wrong)}\
button{margin-top:.5rem;padding:.6rem 1rem;border:1px solid #1d4ed8;\
border:1px solid var(--act);background:#1d4ed8;background:var(--act);color:#fff;\
color:var(--on);font-weight:600;cursor:pointer}\
button.quiet{background:transparent;color:inherit;border-color:#6b7280;\
border-color:var(--line);font-weight:400}\
input:focus,button:focus{outline:3px solid #1d4ed8;outline:3px solid var(--act);\
outline-offset:2px}\
section{margin-top:2.5rem;padding-top:1.5rem;border-top:1px solid #6b7280;\
border-top:1px solid var(--line)}\
.small{font-size:.95rem;margin:.4rem 0 0}\
.network{padding-left:.75rem;border-left:4px solid #6b7280;border-left:4px solid var(--line)}\
.wrong{padding:.75rem;border:2px solid #b91c1c;border:2px solid var(--wrong);\
border-radius:.5rem}";

#[cfg(test)]
mod tests;
