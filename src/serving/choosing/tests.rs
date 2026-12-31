use std::time::Duration;

use tokio::time::Instant;

use super::trying::{waits, APART, AT_MOST};
use super::{within, Chosen};

/// The page is answered in time, and what was begun goes on.
#[tokio::test(start_paused = true)]
async fn whoever_waits_too_long_is_told_that_it_is_not_certain() {
    let (tell, told) = tokio::sync::oneshot::channel();
    let claiming = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_mins(1)).await;
        let _ = tell.send(());
        Chosen::Claimed
    });

    let came = within(Duration::from_secs(30), claiming).await;

    assert_eq!(came, Chosen::Unsure { said_yes: false });
    assert!(told.await.is_ok());
    let quick = tokio::spawn(async { Chosen::Claimed });
    assert_eq!(
        within(Duration::from_secs(30), quick).await,
        Chosen::Claimed
    );
}

/// However long each try takes, none is begun once five minutes are over.
#[tokio::test(start_paused = true)]
async fn no_try_is_begun_after_five_minutes() {
    for (long, tries) in [(0, 20), (50, 5), (400, 1)] {
        let first = Instant::now();
        let until = first + AT_MOST;
        let mut begun = Vec::new();
        while waits(APART, until).await {
            begun.push(first.elapsed());
            tokio::time::sleep(Duration::from_secs(long)).await;
        }

        assert_eq!(begun.len(), tries, "{long}");
        assert!(begun.last().is_some_and(|last| *last <= AT_MOST), "{long}");
    }
}
