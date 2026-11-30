// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! List your MWA ASVO jobs with the giant-squid library only (no CLI code).
//! The Python twin is `list_jobs.py`.
//!
//! ```text
//! MWA_ASVO_API_KEY=<your key> cargo run --example list_jobs
//! ```
//!
//! Set `MWA_ASVO_API_KEY` in the environment (the key is a secret, so it is not a constant). Set
//! `MWA_ASVO_HOST` to use a server other than the production MWA ASVO, for example
//! `https://test-asvo.mwatelescope.org`. If `HOME` is set, the session is cached in the token file that
//! giant-squid and mwa-cli share.

use std::env;
use std::error::Error;
use std::path::Path;

use std::num::NonZeroU64;

use mwa_giant_squid::mwa_asvo::api::openapi::JobState;
use mwa_giant_squid::{
    default_token_cache_path, JobsFilter, MwaAsvoClient, MwaAsvoClientConfig, DEFAULT_MWA_ASVO_HOST,
};

/// List only the jobs from the past this many days (1 to 30). `None` is the API's default.
const DAYS: Option<NonZeroU64> = NonZeroU64::new(7);

/// The environment variable that holds the API key.
const ENV_API_KEY: &str = "MWA_ASVO_API_KEY";
/// The environment variable that overrides the MWA ASVO host.
const ENV_HOST: &str = "MWA_ASVO_HOST";
/// The environment variable that holds the home directory.
const ENV_HOME: &str = "HOME";
/// The exit code of a program that failed.
const EXIT_FAILURE: i32 = 1;

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e}");
        std::process::exit(EXIT_FAILURE);
    }
}

/// Make a client from the environment. The library reads no environment
/// variables, so this program (the caller) reads them. If `HOME` is set, the
/// session is cached in the token file that giant-squid and mwa-cli share.
fn make_client() -> Result<MwaAsvoClient, Box<dyn Error>> {
    let api_key = env::var(ENV_API_KEY).map_err(|_| format!("{ENV_API_KEY} is not set"))?;
    let host = env::var(ENV_HOST).unwrap_or_else(|_| DEFAULT_MWA_ASVO_HOST.to_string());
    let mut config = MwaAsvoClientConfig::new(host, api_key);
    config.token_cache_path = env::var(ENV_HOME)
        .ok()
        .map(|home| default_token_cache_path(Path::new(&home)));
    Ok(MwaAsvoClient::new(config)?)
}

/// List the jobs, then say how many are ready for download.
fn run() -> Result<(), Box<dyn Error>> {
    let client = make_client()?;
    let jobs = client.get_jobs(&JobsFilter {
        days: DAYS,
        ..JobsFilter::default()
    })?;

    if jobs.0.is_empty() {
        println!("You have no jobs.");
        return Ok(());
    }

    println!("{:>10}  {:>10}  {:<24}  State", "Job ID", "Obsid", "Type");
    for job in &jobs.0 {
        println!(
            "{:>10}  {:>10}  {:<24}  {}",
            job.job_id(),
            job.obs_id(),
            job.job_type.to_string(),
            job.job_state
        );
    }

    // An example of using the library's filters: only the ready jobs.
    let ready = jobs.filter(&[], &[], &[], &[JobState::Completed]);
    println!("{} of the jobs are ready for download.", ready.0.len());

    Ok(())
}
