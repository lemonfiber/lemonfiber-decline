use super::{page, Asked, Said, Wrong};
use crate::declining::Standing;

fn asked(wrong: Option<Wrong>, encrypted: bool) -> String {
    page(&Said::Asked(Asked {
        token: "secret",
        name: "Ana",
        least: 12,
        encrypted,
        wrong,
    }))
}

/// Every page there is.
fn pages() -> Vec<String> {
    let mut pages = vec![
        asked(None, false),
        asked(None, true),
        page(&Said::Chosen("Ana".to_owned())),
        page(&Said::Untold),
        page(&Said::Limited),
    ];
    pages.extend(
        [Wrong::Short, Wrong::Differ, Wrong::Unanswered].map(|wrong| asked(Some(wrong), false)),
    );
    pages.extend(
        [
            Standing::Declined,
            Standing::StillOpen,
            Standing::NotCertain,
            Standing::AlreadyDeclined,
            Standing::NoLongerOpen,
            Standing::Accepted,
            Standing::Silent,
            Standing::Refused,
        ]
        .map(|standing| page(&Said::Standing(standing))),
    );
    pages
}

/// Nothing is fetched and nothing runs, so the address reaches nobody else and the page works
/// on a phone without script.
#[test]
fn no_page_loads_or_runs_anything() {
    for shown in pages() {
        for reach in [
            "<script", "<link", "<img", "<iframe", "<a ", "@import", "url(", "http:", "https:",
            "href=", "src=", "onclick", "onload", "onsubmit",
        ] {
            assert!(!shown.contains(reach), "{reach}");
        }
        assert!(shown.contains("<meta name=\"referrer\" content=\"no-referrer\">"));
    }
}

/// One heading says what the page is about, the title says it too, and its language is named.
#[test]
fn every_page_reads_well_to_a_screen_reader() {
    for shown in pages() {
        assert_eq!(shown.matches("<h1>").count(), 1);
        let after = shown.split("<h1>").nth(1).unwrap_or_default();
        let heading = after.split("</h1>").next().unwrap_or_default();
        assert!(!heading.is_empty());
        assert!(shown.contains(&format!("<title>{heading} - Your invitation</title>")));
        assert!(shown.contains("<html lang=\"en\">") && shown.contains("<main>"));
        assert!(!shown.contains("user-scalable") && !shown.contains("maximum-scale"));
    }
}

#[test]
fn an_open_invitation_names_who_it_is_for_and_asks_for_the_password_twice() {
    let shown = asked(None, false);

    assert!(shown.contains("<label for=\"name\">Your name</label>"));
    assert!(shown.contains("value=\"Ana\" autocomplete=\"username\" readonly>"));
    assert!(shown.contains("action=\"/invitation/secret/password\""));
    assert!(shown.contains("<label for=\"password\">A new password</label>"));
    assert!(shown.contains("<label for=\"again\">The same password again</label>"));
    assert_eq!(shown.matches("type=\"password\"").count(), 2);
    assert_eq!(shown.matches("autocomplete=\"new-password\"").count(), 2);
    assert!(shown.contains("You also use this name and password on your television."));
    assert!(shown.contains("At least 12 characters."));
    assert!(shown.contains("action=\"/invitation/secret/decline\""));
    assert!(!shown.contains("role=\"alert\"") && !shown.contains(" aria-invalid="));
}

/// It is said above the field, so before anything is typed.
#[test]
fn whether_the_page_is_encrypted_is_said_before_a_password_is_typed() {
    for (encrypted, said, not) in [
        (false, "This page is not encrypted.", "is sent encrypted."),
        (true, "is sent encrypted.", "This page is not encrypted."),
    ] {
        let shown = asked(None, encrypted);
        let above = shown.split("<form").next().unwrap_or_default();

        assert!(above.contains(said));
        assert!(!shown.contains(not));
    }
}

#[test]
fn a_password_that_was_not_taken_says_why_and_leaves_the_fields_empty() {
    for (wrong, said, marked) in [
        (
            Wrong::Short,
            "<strong>That password is too short.</strong> Choose one of at least 12 characters.",
            2,
        ),
        (
            Wrong::Differ,
            "<strong>These two passwords are not the same.</strong> Type them again.",
            2,
        ),
        (
            Wrong::Unanswered,
            "Your password was not changed. Your invitation still stands. Try again in a moment.",
            0,
        ),
    ] {
        let shown = asked(Some(wrong), false);

        assert!(shown.contains("role=\"alert\"") && shown.contains(said));
        assert_eq!(shown.matches(" aria-invalid=\"true\"").count(), marked);
        assert_eq!(shown.matches("value=").count(), 1);
    }
}

#[test]
fn a_chosen_password_says_who_to_sign_in_as() {
    let shown = page(&Said::Chosen("Ana".to_owned()));

    assert!(shown.contains("<h1>Your password is set</h1>"));
    assert!(shown.contains("Sign in now as <strong>Ana</strong>") && !shown.contains("<form"));
    assert!(shown.contains("your account is locked, wait a few minutes and try again."));
    assert!(shown.contains("ask whoever sent the invitation."));
    assert!(!shown.contains("may still be."));

    let shown = page(&Said::ChosenNotAlone("Ana".to_owned()));
    assert!(shown.contains("<h1>Your password is set</h1>"));
    assert!(shown.contains("signed in to your account before may still be."));
    assert!(shown.contains("for a new one and choose a password again."));
    assert!(shown.contains("at the address in your invitation."));
}

#[test]
fn whoever_cannot_sign_in_yet_is_not_sent_to_try() {
    let shown = page(&Said::ChosenOff("<Ana>".to_owned()));

    assert!(shown.contains("<h1>Your password is set</h1>"));
    assert!(shown.contains("switched off right now") && shown.contains("&lt;Ana&gt;"));
    assert!(shown.contains("ask for a new one") && !shown.contains("Sign in now"));
}

#[test]
fn a_password_that_may_not_be_set_is_to_be_tried_first() {
    let shown = page(&Said::Unsure("<Ana>".to_owned()));

    assert!(shown.contains("<h1>It is not certain that your password is set</h1>"));
    assert!(shown.contains("First try to sign in as <strong>&lt;Ana&gt;</strong>"));
    assert!(shown.contains("open your invitation again") && shown.contains("ask whoever sent it."));
    assert!(!shown.contains("not changed") && !shown.contains("<form"));
}

#[test]
fn an_invitation_that_is_not_open_says_the_approved_words_and_offers_nothing() {
    for (standing, heading, words) in [
        (
            Standing::NoLongerOpen,
            "This invitation is no longer open",
            "If you already chose a password, sign in with it at the address in your invitation. \
             If not, ask whoever sent the invitation for a new one.",
        ),
        (
            Standing::Accepted,
            "This invitation was used already",
            "If that was you, sign in with the password you chose, at the address in your \
             invitation. If that doesn't work, ask whoever sent it for a new one. If it wasn't \
             you, tell them.",
        ),
        (
            Standing::Declined,
            "You declined the invitation",
            "The account made for you can no longer be signed in to.",
        ),
        (
            Standing::StillOpen,
            "Your account is not closed yet",
            "can still be signed in to. The house keeps trying to close it.",
        ),
        (
            Standing::NotCertain,
            "It is not certain that your account is closed",
            "is not known, and the house keeps trying to close it.",
        ),
        (
            Standing::AlreadyDeclined,
            "This invitation was declined",
            "ask whoever sent it for a new one.",
        ),
        (
            Standing::Silent,
            "The house is not answering right now",
            "Nothing was declined.",
        ),
        (
            Standing::Refused,
            "This invitation cannot be declined here",
            "Tell whoever sent it",
        ),
    ] {
        let shown = page(&Said::Standing(standing));

        assert!(shown.contains(&format!("<h1>{heading}</h1>")), "{heading}");
        assert!(shown.contains(words), "{words}");
        assert!(!shown.contains("<form"));
    }
}

#[test]
fn a_name_and_a_secret_are_escaped() {
    let shown = page(&Said::Asked(Asked {
        token: "x\"><a",
        name: "<b>\"A&o'\"</b>",
        least: 12,
        encrypted: true,
        wrong: None,
    }));

    assert!(shown.contains("value=\"&lt;b&gt;&quot;A&amp;o&#39;&quot;&lt;/b&gt;\""));
    assert!(shown.contains("action=\"/invitation/x&quot;&gt;&lt;a/password\""));
    let chosen = page(&Said::Chosen("<i>".to_owned()));
    assert!(chosen.contains("<strong>&lt;i&gt;</strong>"));
}
