//! A one-shot, opt-in check of the real desktop sign-in flow. No launcher
//! profile is opened, and the returned account is never saved or displayed.
use minecraft_core::{auth, diagnostics::scrub, job::Job};
use std::process::ExitCode;

fn main() -> ExitCode {
    if !std::env::args().skip(1).eq(["--sign-in"]) {
        eprintln!("Pass --sign-in to open the Microsoft account picker once.");
        return ExitCode::from(2);
    }

    let job = Job::observed();
    let mut opened = false;
    let result = auth::sign_in(&job, |url| {
        if webbrowser::open(&url).is_ok() {
            opened = true;
        } else {
            job.cancel();
        }
    });
    if !opened {
        eprintln!("Could not open Microsoft sign-in.");
        return ExitCode::FAILURE;
    }
    match result {
        Ok(_) => {
            println!(
                "Minecraft sign-in, Java Edition ownership and profile verified. Nothing saved."
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", scrub(&error.to_string()));
            ExitCode::FAILURE
        }
    }
}
