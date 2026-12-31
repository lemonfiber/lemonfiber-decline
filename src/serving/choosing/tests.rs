use std::time::Duration;

use super::{within, Chosen};

/// The page is answered in time, and what was begun goes on.
#[tokio::test(start_paused = true)]
async fn whoever_waits_too_long_is_told_that_it_is_not_certain() {
    let (tell, told) = tokio::sync::oneshot::channel();
    let claiming = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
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
