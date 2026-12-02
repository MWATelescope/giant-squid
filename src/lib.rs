// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! The official Murchison Widefield Array All-Sky Virtual Observatory (MWA ASVO) command line client.
//!
//! This crate is the library of the `giant-squid` command. The MWA ASVO API (its OpenAPI
//! schema) decides its methods, types, names and defaults. It reads no environment variable,
//! prints nothing (it logs through the [`log`](https://docs.rs/log) crate) and returns typed
//! errors.
//!
//! # Where to start
//!
//! - [`MwaAsvoClient`] does everything: it lists, submits, cancels, waits for and downloads
//!   jobs. Make one from an [`MwaAsvoClientConfig`] (the host, your API key, the API timeout
//!   and the token cache path). [`client_config_from_env`] reads the same environment
//!   variables as the command does.
//! - **List:** [`MwaAsvoClient::get_jobs`] with a [`JobsFilter`]. It returns an
//!   [`MwaAsvoJobVec`] of [`MwaAsvoJob`].
//! - **Submit:** [`MwaAsvoClient::submit_download_job`],
//!   [`MwaAsvoClient::submit_preprocess_job`] (conversion and imaging) and
//!   [`MwaAsvoClient::submit_image_from_job`]. The request bodies and their checks are in
//!   [`mwa_asvo::api::job_params`], and the schema's types are in
//!   [`mwa_asvo::api::openapi`].
//! - **Manta-ray-client CSV files:** [`MwaAsvoClient::submit_csv_file`] reads a file, checks
//!   every line and submits its jobs. [`read_manta_ray_csv`] and [`parse_manta_ray_csv`] read
//!   the jobs without a client, and [`CsvDefaults`] holds the defaults of the lines.
//! - **Wait:** [`MwaAsvoClient::wait_for_jobs`] with [`WaitOptions`].
//! - **Cancel:** [`MwaAsvoClient::cancel_job`].
//! - **Download:** [`MwaAsvoClient::download_job`] with [`DownloadOptions`], and an optional
//!   [`DownloadProgress`] callback.
//! - **Errors:** [`MwaAsvoApiError`] for MWA ASVO API calls, [`MwaAsvoError`] for downloads
//!   and job checks, and [`ObsIdError`] for an Obs ID that is not valid.
//!
//! A [`MwaAsvoClient`] is `Send + Sync`: threads can share one client.
//!
//! The `bin` feature (on by default) builds the command line program. A program that uses
//! only the library can turn it off with `default-features = false`.
//!
//! The Python package `mwa-giant-squid` has the same API with the same names.
//! See the [README](https://github.com/MWATelescope/giant-squid#using-giant-squid-as-a-library)
//! for examples in Rust and Python.

// `#[macro_use]` here, on `mwa_asvo::api` and on `mwa_asvo::api::openapi` puts the
// generated `cmd_help_text!` in scope in the modules declared after this one (the Python
// module uses it in doc attributes, where a `use` of it cannot be resolved).
#[macro_use]
pub mod mwa_asvo;
// The CLI definition needs clap, which only the binary feature pulls in. It
// lives here rather than in src/bin so that tests can parse argument
// vectors directly - see docs/history/TESTING.md.
#[cfg(feature = "bin")]
pub mod cli;
mod helpers;
mod obs_id;
// The Python module. Built by maturin; see pyproject.toml.
#[cfg(feature = "python")]
mod python;
/// Collects the Python stub information for the `stub_gen` binary.
#[cfg(feature = "python-stubgen")]
#[doc(hidden)]
pub use python::stub_info;
#[cfg(test)]
mod test_common;
#[cfg(test)]
mod test_config;

// The public API: each item has one path. The OpenAPI schema's types, the
// job arguments and their checks are in `mwa_asvo::api`, and the error codes
// of `--json` in `mwa_asvo::error_response`; everything else is here.
pub use helpers::{
    check_file_sha1_hash, parse_ids_from_text, parse_job_ids_and_obs_ids_from_file,
    parse_job_ids_only, parse_many_job_ids_or_obs_ids, parse_obs_ids_only, parse_utc_time,
    JobIdsAndObsIds, ParseError, OBS_ID_HINT,
};
/// The jiff crate, for the dates and times in this crate's API (for example
/// the `created` field of a job), so that a program uses the same jiff version.
pub use jiff;
pub use mwa_asvo::api::client::{
    JobsFilter, MwaAsvoClient, MwaAsvoClientConfig, ObsIdJobParams, SubmitManyResult,
    DEFAULT_API_TIMEOUT, DEFAULT_MWA_ASVO_HOST, ENDPOINT_DOWNLOAD_JOB, ENDPOINT_IMAGE_FROM_JOB,
    ENDPOINT_JOBS, ENDPOINT_PREPROCESS_JOB,
};
pub use mwa_asvo::api::error::MwaAsvoApiError;
pub use mwa_asvo::download::{
    DownloadManyOptions, DownloadManyResult, DownloadOptions, DownloadProgress, DownloadTarget,
    BYTES_PER_MIB, DEFAULT_CONCURRENT_DOWNLOADS, DEFAULT_DOWNLOAD_BUFFER_SIZE,
    DEFAULT_DOWNLOAD_RETRY_DURATION, MIN_DOWNLOAD_BUFFER_SIZE,
};
pub use mwa_asvo::env::{
    client_config_from_env, DownloadSettings, ENV_GIANT_SQUID_BUF_SIZE, ENV_GIANT_SQUID_DELIVERY,
    ENV_GIANT_SQUID_DELIVERY_FORMAT, ENV_GIANT_SQUID_DOWNLOAD_RETRY_SECS, ENV_HOME,
    ENV_MWA_ASVO_API_KEY, ENV_MWA_ASVO_API_TIMEOUT, ENV_MWA_ASVO_HOST,
};
pub use mwa_asvo::error::MwaAsvoError;
pub use mwa_asvo::job_fields::{job_field_names, job_field_value, parse_job_field};
pub use mwa_asvo::manta_ray_csv::{
    parse_manta_ray_csv, read_manta_ray_csv, CsvDefaults, CsvError, CsvFileError, CsvJob,
    CsvJobFailure, CsvJobParams, CsvJobsFailed, CsvRowError, CsvSubmitError,
};
pub use mwa_asvo::token_store::{default_token_cache_path, StoredTokens};
pub use mwa_asvo::types::{MwaAsvoJob, MwaAsvoJobId, MwaAsvoJobVec, SIGNED_URL_LIFETIME_DAYS};
pub use mwa_asvo::wait::{
    WaitOptions, DEFAULT_WAIT_INITIAL_DELAY, DEFAULT_WAIT_POLL_INTERVAL,
    DEFAULT_WAIT_RETRY_DURATION,
};
pub use obs_id::{ObsId, ObsIdError};
