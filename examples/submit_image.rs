// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Submit an imaging job for one observation (the FITS images are its output), with the giant-squid library
//! only (no CLI code).
//! The Python twin is `submit_image.py`.
//!
//! ```text
//! MWA_ASVO_API_KEY=<your key> cargo run --example submit_image
//! ```
//!
//! Set `MWA_ASVO_API_KEY` in the environment (the key is a secret, so it is not a constant). Set
//! `MWA_ASVO_HOST` to use a server other than the production MWA ASVO, for example
//! `https://test-asvo.mwatelescope.org`. If `HOME` is set, the session is cached in the token file that
//! giant-squid and mwa-cli share.

use std::env;
use std::error::Error;
use std::path::Path;

use mwa_giant_squid::mwa_asvo::api::job_params::{imaging_params, PreprocessJobParams};
use mwa_giant_squid::mwa_asvo::api::openapi::ImageOutputMode;
use mwa_giant_squid::{
    default_token_cache_path, MwaAsvoClient, MwaAsvoClientConfig, ObsId, DEFAULT_MWA_ASVO_HOST,
};

/// The observation to submit the job for.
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

/// Submit the job, and print its Job ID. The job has the defaults of the MWA ASVO.
fn run() -> Result<(), Box<dyn Error>> {
    let obs_id = ObsId::validate(OBS_ID)?;
    let client = make_client()?;

    let params = PreprocessJobParams::from(imaging_params(obs_id, ImageOutputMode::Fits));
    let reply = client.submit_preprocess_job(&params)?;

    println!("Submitted Job ID {}: {}", reply.job_id, reply.message);
    Ok(())
}
