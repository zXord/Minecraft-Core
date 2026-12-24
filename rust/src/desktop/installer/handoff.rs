//! The UI keeps the choices in memory. The installer only sees a go-ahead
//! and answers after its program-file and shell work. Silent installs bypass
//! this protocol, so there is no silent switch for removing user content.
use crate::profile::removal::{Choices, Review};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    path::Path,
    time::{Duration, Instant},
};

pub(in crate::desktop) fn apply(
    stage: &Path,
    review: Option<Review>,
    choices: Choices,
) -> Result<()> {
    if choices != Choices::default() {
        review
            .as_ref()
            .context("Review the folders before removing them.")?
            .check(choices)?;
    }
    let done = stage.join("done");
    let failed = stage.join("failed");
    ensure!(
        !done.try_exists()? && !failed.try_exists()?,
        "Close this window and run setup again."
    );
    File::create_new(stage.join("apply")).context("Could not start setup. Try again.")?;
    let start = Instant::now();
    loop {
        ensure!(
            !failed.try_exists()?,
            "Close Core Launcher from the system tray and try again. Your data was kept."
        );
        if done.try_exists()? {
            if let Some(review) = review {
                review.apply(choices).context(
                    "Core Launcher was removed. Some selected files could not be deleted.",
                )?;
            }
            return Ok(());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(120),
            "Windows did not finish setup. No user data was removed."
        );
        std::thread::sleep(Duration::from_millis(60));
    }
}

#[cfg(test)]
mod tests;
