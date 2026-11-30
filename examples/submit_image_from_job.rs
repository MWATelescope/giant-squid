// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Submit an imaging job from a conversion job, with the giant-squid library only (no CLI code). The Python twin
//! is `submit_image_from_job.py`.
//!
//! The program submits a conversion job, waits until it is ready, then submits an imaging job from it, with the
//! FITS images as its output.
//!
//! ```text
//! MWA_ASVO_API_KEY=<your key> cargo run --example submit_image_from_job
//! ```
//!
//! Set `MWA_ASVO_API_KEY` in the environment (the key is a secret, so it is not a constant). Set
//! `MWA_ASVO_HOST` to use a server other than the production MWA ASVO, for example
//! `https://test-asvo.mwatelescope.org`. If `HOME` is set, the session is cached in the token file that
//! giant-squid and mwa-cli share.

use std::env;
use std::error::Error;
use std::path::Path;

use mwa_giant_squid::mwa_asvo::api::job_params::{
    conversion_params, image_from_job_params, PreprocessJobParams,
};
use mwa_giant_squid::mwa_asvo::api::openapi::ImageOutputMode;
use mwa_giant_squid::{
    default_token_cache_path, MwaAsvoClient, MwaAsvoClientConfig, ObsId, WaitOptions,
    DEFAULT_MWA_ASVO_HOST,
};

/// The observation to make the conversion job for.
const OBS_ID: u64 = 1_065_880_128;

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

/// Submit a conversion job, wait for it, then submit an imaging job from it.
fn run() -> Result<(), Box<dyn Error>> {
    let obs_id = ObsId::validate(OBS_ID)?;
    let client = make_client()?;

    // The conversion job, with the defaults of the MWA ASVO.
    let params = PreprocessJobParams::from(conversion_params(obs_id));
    let conversion = client.submit_preprocess_job(&params)?;
    println!(
        "Submitted conversion Job ID {}: {}",
        conversion.job_id, conversion.message
    );

    // This can take a long time. It fails if the job has an error or is cancelled.
    println!("Waiting for conversion Job ID {}...", conversion.job_id);
    client.wait_for_jobs(&[conversion.job_id], &WaitOptions::default())?;

    // The imaging job from the conversion job. The MWA ASVO takes the Obs ID from it.
    let imaging = client.submit_image_from_job(&image_from_job_params(
        conversion.job_id,
        ImageOutputMode::Fits,
    ))?;
    println!(
        "Submitted imaging Job ID {}: {}",
        imaging.job_id, imaging.message
    );
    Ok(())
}
