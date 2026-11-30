// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Download the files of a ready MWA ASVO job with the giant-squid library only (no CLI code). The Python twin
//! is `download.py`.
//!
//! ```text
//! MWA_ASVO_API_KEY=<your key> cargo run --example download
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

use mwa_giant_squid::{
    default_token_cache_path, DownloadOptions, DownloadProgress, MwaAsvoClient,
    MwaAsvoClientConfig, DEFAULT_MWA_ASVO_HOST,
};

/// The job to download. It must be ready.
const JOB_ID: u64 = 1;
/// The directory to download to. It must exist. The files go in `DOWNLOAD_DIR/<JOB_ID>`.
const DOWNLOAD_DIR: &str = ".";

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

/// Print the start and the end of the download of each file.
fn progress(event: DownloadProgress) {
    match event {
        DownloadProgress::Started {
            label, total_bytes, ..
        } => println!("{label} {total_bytes} bytes"),
        DownloadProgress::Finished => println!("Finished."),
        DownloadProgress::Advanced { .. } => {}
    }
}

/// Download the job, and say where its files are.
fn run() -> Result<(), Box<dyn Error>> {
    let job_id = NonZeroU64::new(JOB_ID).ok_or("JOB_ID must not be 0")?;
    let download_dir = Path::new(DOWNLOAD_DIR);
    let client = make_client()?;

    // `DownloadOptions::new` has the defaults of the `giant-squid` command.
    let options = DownloadOptions {
        progress: Some(&progress),
        ..DownloadOptions::new(download_dir)
    };
    let job = client.download_job(job_id, &options)?;

    let destination = job.download_destination(download_dir, options.job_subdirectory);
    println!(
        "Downloaded Job ID {} to {}",
        job.job_id(),
        destination.display()
    );
    Ok(())
}
