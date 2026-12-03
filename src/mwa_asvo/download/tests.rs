// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Tests for the download path, run against a local mock
//! server. Nothing is fetched from Acacia.
//!
//! The mock server serves the job's file as well as the API, so a real
//! download runs end to end: the bytes are fetched, written or untarred,
//! and the SHA1 checked, without Acacia being involved.
//!
//! Resume is covered here, for both forms of download:
//!
//! - `--keep-tar`: a partial tar file is resumed with a range request, and a
//!   complete file that matches the hash is skipped (section "Resume").
//! - Stream-untar: a retry carries on from the failed attempt (`retries`),
//!   a new run carries on from the files that an earlier run wrote
//!   (`reruns`), and the resume file of an earlier run is used when it is
//!   still valid (`sidecar`).
//!
//! The `unsafe_paths` module covers tar entries whose path is not inside
//! the download directory.

use httpmock::prelude::*;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use tempfile::TempDir;

use crate::mwa_asvo::{
    DownloadOptions, DownloadProgress, MwaAsvoApiError, MwaAsvoClient, MwaAsvoError, MwaAsvoJobVec,
    DEFAULT_DOWNLOAD_BUFFER_SIZE,
};
use crate::test_common::*;
use crate::test_config::client_config;

/// The name the file is served under, and so the name it lands under:
/// the output path is the last segment of the download URL.
const DOWNLOAD_PATH: &str = "/downloads/1065880128_12345_meta.tar";
const DOWNLOAD_FILE: &str = "1065880128_12345_meta.tar";

/// A completed job whose `product` points at the mock server, in the shape
/// a real completed job uses.
fn ready_job_serving(url: &str, size: u64, sha1: &str) -> Value {
    let mut detail = job_detail(TEST_JOB_ID as i64, TEST_OBS_ID, "completed", 1);
    detail["product"] = json!({
        "files": [{ "type": "acacia", "url": url, "size": size, "sha1": sha1 }]
    });
    detail
}

fn sha1_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(bytes);
    crate::helpers::to_hex(&hasher.finalize())
}

/// A tar archive holding one small file, as a UTF-8 string so it can be
/// served as a body. Tar headers and ASCII contents are all valid UTF-8.
fn tar_containing(name: &str, contents: &str) -> String {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(contents.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, name, contents.as_bytes())
        .expect("could not build the test tar");
    let bytes = builder.into_inner().expect("could not finish the test tar");
    String::from_utf8(bytes).expect("an ASCII tar should be valid UTF-8")
}

/// Download options writing into a temporary directory, with no progress
/// callback and retries disabled.
///
/// Retries are disabled because a test that deliberately triggers a
/// transient download failure would otherwise retry under exponential
/// backoff for fifteen minutes.
/// The directory `dir`, held open, as a download writes through it.
fn root_of(dir: &TempDir) -> super::DownloadRoot {
    super::DownloadRoot::open(dir.path()).expect("could not open the download directory")
}

fn options<P: AsRef<std::path::Path> + ?Sized>(dir: &P) -> DownloadOptions<'_> {
    DownloadOptions {
        keep_tar: false,
        no_resume: false,
        hash: true,
        download_dir: dir.as_ref(),
        job_subdirectory: false,
        progress: None,
        download_number: 1,
        download_count: 1,
        buffer_size: DEFAULT_DOWNLOAD_BUFFER_SIZE,
        retry_duration: std::time::Duration::ZERO,
        should_stop: None,
    }
}

/// `DownloadOptions::new` gives the defaults of the `giant-squid` command and
/// of the Python module.
#[test]
fn new_download_options_have_the_command_defaults() {
    let opts = DownloadOptions::new(std::path::Path::new("/data"));
    assert_eq!(opts.download_dir, std::path::Path::new("/data"));
    assert!(!opts.keep_tar);
    assert!(!opts.no_resume);
    assert!(opts.hash);
    assert!(opts.job_subdirectory);
    assert!(opts.progress.is_none());
    assert!(opts.should_stop.is_none());
    assert_eq!(opts.download_number, 1);
    assert_eq!(opts.download_count, 1);
    assert_eq!(opts.buffer_size, DEFAULT_DOWNLOAD_BUFFER_SIZE);
    assert_eq!(opts.retry_duration, crate::DEFAULT_DOWNLOAD_RETRY_DURATION);
}

/// `DownloadManyOptions::new` gives the same defaults as
/// `DownloadOptions::new`, and `DEFAULT_CONCURRENT_DOWNLOADS`.
#[test]
fn new_download_many_options_have_the_command_defaults() {
    let many = crate::DownloadManyOptions::new(std::path::Path::new("/data"));
    let one = DownloadOptions::new(std::path::Path::new("/data"));
    assert_eq!(many.download_dir, one.download_dir);
    assert_eq!(many.keep_tar, one.keep_tar);
    assert_eq!(many.no_resume, one.no_resume);
    assert_eq!(many.hash, one.hash);
    assert_eq!(many.job_subdirectory, one.job_subdirectory);
    assert_eq!(many.buffer_size, one.buffer_size);
    assert_eq!(many.retry_duration, one.retry_duration);
    assert_eq!(many.concurrency, crate::DEFAULT_CONCURRENT_DOWNLOADS);
    assert!(many.progress.is_none());
    assert!(many.should_stop.is_none());
}

/// A buffer of 0 bytes is refused before any request: the test server has
/// no job list, so a job list request would give another error.
#[test]
fn a_buffer_size_of_zero_is_refused_before_any_request() {
    let env = TestEnv::with_session();
    let dir = TempDir::new().expect("could not create a download directory");
    let dir = dir.path().display().to_string();
    let opts = DownloadOptions {
        buffer_size: 0,
        ..options(&dir)
    };
    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let obs_id = TEST_OBS_ID.parse().expect("the test obsid should parse");

    let errors = [
        client.download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts),
        client.download_obs(obs_id, &opts),
        client.download_job_from(
            &MwaAsvoJobVec(vec![]),
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &opts,
        ),
        client.download_obs_from(&MwaAsvoJobVec(vec![]), obs_id, &opts),
    ];

    for result in errors {
        let err = result.expect_err("a buffer of 0 bytes");
        assert_eq!(
            err.to_string(),
            "Invalid buffer_size: must be at least 1 (got 0)"
        );
        assert!(matches!(err, MwaAsvoError::InvalidOption { .. }), "{err:?}");
    }
}

#[test]
fn downloading_an_unknown_job_id_is_reported() {
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect_err("expected the download to fail");

    match err {
        MwaAsvoError::NoMwaAsvoJob(job_id) => {
            assert_eq!(job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID)
        }
        other => panic!("expected NoMwaAsvoJob, got {other:?}"),
    }
}

#[test]
fn a_failed_job_listing_is_reported_as_an_api_error() {
    let env = TestEnv::with_session();
    env.server.mock(|when, then| {
        when.method(POST).path("/api/v2/jobs/list");
        then.status(500)
            .header("content-type", "application/json")
            .json_body(error_response("INTERNAL_ERROR", "the job list failed"));
    });
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect_err("expected the download to fail");

    assert!(
        matches!(err, MwaAsvoError::Api(_)),
        "expected Api, got {err:?}"
    );
}

#[test]
fn downloading_a_job_that_is_not_ready_is_reported() {
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![job_detail(
        TEST_JOB_ID as i64,
        TEST_OBS_ID,
        "queued",
        1,
    )]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect_err("expected the download to fail");

    match err {
        MwaAsvoError::NotReady { job_id, .. } => {
            assert_eq!(job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID)
        }
        other => panic!("expected NotReady, got {other:?}"),
    }
}

/// A job with no `product` at all - which is every job that hasn't
/// completed, and any completed job the server describes differently than
/// expected - has no files to fetch.
#[test]
fn a_ready_job_reports_that_it_has_no_files() {
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![job_detail(
        TEST_JOB_ID as i64,
        TEST_OBS_ID,
        "completed",
        1,
    )]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect_err("expected the download to fail");

    match err {
        MwaAsvoError::NoFiles(job_id) => {
            assert_eq!(job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID)
        }
        other => panic!("expected NoFiles, got {other:?}"),
    }
    assert_eq!(
        std::fs::read_dir(dir.path())
            .expect("the download directory should exist")
            .count(),
        0,
        "nothing should have been written"
    );
}

#[test]
fn downloading_an_unknown_obs_id_is_reported() {
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![job_detail(1, "1061311664", "completed", 1)]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let obs_id = TEST_OBS_ID.parse().expect("the test obsid should parse");
    let err = client
        .download_obs(obs_id, &options(&dir.path().display().to_string()))
        .expect_err("expected the download to fail");

    assert!(matches!(err, MwaAsvoError::NoObsId(_)), "expected NoObsid");
}

#[test]
fn an_obs_id_whose_only_job_is_unfinished_is_reported() {
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![job_detail(
        TEST_JOB_ID as i64,
        TEST_OBS_ID,
        "staging",
        1,
    )]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let obs_id = TEST_OBS_ID.parse().expect("the test obsid should parse");
    let err = client
        .download_obs(obs_id, &options(&dir.path().display().to_string()))
        .expect_err("expected the download to fail");

    assert!(
        matches!(err, MwaAsvoError::NoJobReadyForObsId(_)),
        "expected NoJobReadyForObsid"
    );
}

#[test]
fn an_obs_id_with_several_ready_jobs_is_ambiguous() {
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![
        job_detail(1, TEST_OBS_ID, "completed", 1),
        job_detail(2, TEST_OBS_ID, "completed", 0),
    ]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let obs_id = TEST_OBS_ID.parse().expect("the test obsid should parse");
    let err = client
        .download_obs(obs_id, &options(&dir.path().display().to_string()))
        .expect_err("expected the download to fail");

    assert!(
        matches!(err, MwaAsvoError::TooManyObsIds(_)),
        "expected TooManyObsids"
    );
}

/// A job whose `product` is present but empty is still not downloadable.
/// Guards against a future `product` mapping quietly producing an empty
/// file list and a silent success.
#[test]
fn a_job_listing_with_an_empty_product_is_not_downloadable() {
    let env = TestEnv::with_session();
    let mut detail = job_detail(TEST_JOB_ID as i64, TEST_OBS_ID, "completed", 1);
    detail["product"] = json!({});
    env.mock_get_jobs(vec![detail]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect_err("expected the download to fail");

    assert!(matches!(err, MwaAsvoError::NoFiles(_)), "expected NoFiles");
}

// ---------------------------------------------------------------------------
// A download that succeeds
// ---------------------------------------------------------------------------

#[test]
fn a_ready_job_downloads_its_file_and_checks_the_hash() {
    let env = TestEnv::with_session();
    let payload = "giant-squid integration test payload";
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        payload.len() as u64,
        &sha1_hex(payload.as_bytes()),
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    assert_eq!(file.calls(), 1);
    let written =
        std::fs::read(dir.path().join(DOWNLOAD_FILE)).expect("the file should be written");
    assert_eq!(written, payload.as_bytes());
}

#[test]
fn a_download_reports_its_progress_to_the_callback() {
    let env = TestEnv::with_session();
    let payload = "giant-squid integration test payload";
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        payload.len() as u64,
        &sha1_hex(payload.as_bytes()),
    )]);

    let events = std::sync::Mutex::new(Vec::new());
    let progress = |event: DownloadProgress| events.lock().unwrap().push(event);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;
    opts.progress = Some(&progress);

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    let events = events.into_inner().unwrap();
    match events.first() {
        Some(DownloadProgress::Started {
            job_id,
            total_bytes,
            position,
            ..
        }) => {
            assert_eq!(*job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID);
            assert_eq!(*total_bytes, payload.len() as u64);
            assert_eq!(*position, 0);
        }
        other => panic!("expected Started first, got {other:?}"),
    }
    assert_eq!(events.last(), Some(&DownloadProgress::Finished));
    let advanced: u64 = events
        .iter()
        .map(|e| match e {
            DownloadProgress::Advanced { bytes } => *bytes,
            _ => 0,
        })
        .sum();
    assert_eq!(
        advanced,
        payload.len() as u64,
        "every byte should be reported"
    );
}

#[test]
fn a_downloaded_tar_is_unpacked_when_keep_tar_is_not_set() {
    let env = TestEnv::with_session();
    let contents = "METAFITS CONTENTS";
    let tar = tar_containing("1065880128.metafits", contents);
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(&tar);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        tar.len() as u64,
        &sha1_hex(tar.as_bytes()),
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir_path),
        )
        .expect("the download should succeed");

    assert_eq!(file.calls(), 1);
    let unpacked = std::fs::read_to_string(dir.path().join("1065880128.metafits"))
        .expect("the archive contents should be unpacked");
    assert_eq!(unpacked, contents);
    assert!(
        !dir.path().join(DOWNLOAD_FILE).exists(),
        "the tar itself should not be kept"
    );
}

#[test]
fn a_hash_mismatch_is_reported() {
    let env = TestEnv::with_session();
    let payload = "giant-squid integration test payload";
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        payload.len() as u64,
        "0000000000000000000000000000000000000000",
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the hash check should fail");

    match err {
        MwaAsvoError::HashMismatch {
            job_id,
            expected_hash,
            calculated_hash,
            ..
        } => {
            assert_eq!(job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID);
            assert_eq!(expected_hash, "0000000000000000000000000000000000000000");
            assert_eq!(calculated_hash, sha1_hex(payload.as_bytes()));
        }
        other => panic!("expected HashMismatch, got {other:?}"),
    }
    // A hash mismatch is classed as transient, so it is retried under
    // exponential backoff in normal use. `options` sets a zero
    // retry_duration so the test doesn't sit in backoff.
    assert_eq!(file.calls(), 1, "retries are disabled in tests");
}

#[test]
fn an_expired_download_url_is_reported_as_gone() {
    let env = TestEnv::with_session();
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(404).body("NoSuchKey");
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        10,
        "0000000000000000000000000000000000000000",
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("a 404 should fail the download");

    match err {
        MwaAsvoError::HttpNotFound { job_id } => {
            assert_eq!(job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID)
        }
        other => panic!("expected HttpNotFound, got {other:?}"),
    }
}

/// A 403 (an expired signature, typically) is permanent, so it must fail
/// immediately rather than being retried with backoff.
#[test]
fn a_forbidden_download_fails_without_retrying() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(403).body("SignatureDoesNotMatch");
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        10,
        "0000000000000000000000000000000000000000",
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("a 403 should fail the download");

    assert_eq!(file.calls(), 1, "a permanent error must not be retried");
    match err {
        MwaAsvoError::HttpStatus { status, .. } => assert_eq!(status, 403),
        other => panic!("expected HttpStatus, got {other:?}"),
    }
}

/// The error of a file request that fails says which job it was for, because
/// the download does not log it as well: the caller reports it once.
#[test]
fn a_failed_file_request_names_the_job() {
    let env = TestEnv::with_session();
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(403).body("SignatureDoesNotMatch");
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        10,
        "0000000000000000000000000000000000000000",
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("a 403 should fail the download");

    assert_eq!(err.job_id(), Some(crate::test_config::TEST_MWA_ASVO_JOB_ID));
    assert!(
        err.to_string().contains(&format!(
            "Job ID {}",
            crate::test_config::TEST_MWA_ASVO_JOB_ID
        )),
        "message: {err}"
    );
}

/// Since schema 1.13 a file's `type` is `acacia`, `scratch` or `dug`. A type
/// that the schema does not list fails the listing, and so the download
/// (it does not skip the file). The user chose this over skipping the file.
#[test]
fn a_file_type_the_schema_does_not_list_fails_the_download() {
    let env = TestEnv::with_session();
    let mut detail = job_detail(TEST_JOB_ID as i64, TEST_OBS_ID, "completed", 1);
    detail["product"] = json!({
        "files": [{ "type": "some_new_delivery", "url": "https://example.org/x.tar", "size": 1 }]
    });
    env.mock_get_jobs(vec![detail]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir_path),
        )
        .expect_err("expected the download to fail");

    assert!(
        matches!(&err, MwaAsvoError::Api(MwaAsvoApiError::BadJson(_))),
        "expected a decode error, got {err:?}"
    );
    assert!(err.to_string().contains("some_new_delivery"), "{err}");
}

// ---------------------------------------------------------------------------
// Resume
// ---------------------------------------------------------------------------

/// A `--keep-tar` download refuses to write through a symbolic link that is
/// already at the place of the tar file, even one that points nowhere.
#[cfg(unix)]
#[test]
fn a_keep_tar_download_refuses_a_symlink() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body("payload");
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        7,
        &sha1_hex(b"payload"),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let elsewhere = TempDir::new().expect("could not create a second directory");
    let target = elsewhere.path().join("victim.tar");
    std::os::unix::fs::symlink(&target, dir.path().join(DOWNLOAD_FILE))
        .expect("could not make the link");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the link should be refused");

    assert!(
        matches!(err, MwaAsvoError::SymlinkInDownloadDir { .. }),
        "{err:?}"
    );
    assert!(!target.exists(), "nothing may be written through the link");
    assert_eq!(file.calls(), 0, "nothing should be fetched");
}

/// A rerun after a refused symbolic link refuses it again. Before, the first
/// run left a resume point at the link with no file, and the rerun skipped
/// the member's data and reported success.
#[cfg(unix)]
#[test]
fn a_rerun_after_a_refused_symlink_refuses_it_again() {
    let env = TestEnv::with_session();
    let name = "1065880128.metafits";
    let tar = tar_containing(name, "METAFITS CONTENTS");
    // The request of a resume after the member: its data starts at 512.
    let after_member = env.server.mock(|when, then| {
        when.method(GET)
            .path(DOWNLOAD_PATH)
            .header("range", "bytes=512-");
        then.status(206).body(&tar[512..]);
    });
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(&tar);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        tar.len() as u64,
        &sha1_hex(tar.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let elsewhere = TempDir::new().expect("could not create a second directory");
    let target = elsewhere.path().join("victim");
    std::fs::write(&target, "ORIGINAL").expect("could not write the target");
    std::os::unix::fs::symlink(&target, dir.path().join(name)).expect("could not make the link");
    let dir_path = dir.path().display().to_string();
    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");

    for run in ["first", "second"] {
        let result = client.download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir_path),
        );
        assert!(
            matches!(result, Err(MwaAsvoError::SymlinkInDownloadDir { .. })),
            "the {run} run should refuse the link"
        );
    }
    assert_eq!(after_member.calls(), 0, "no run resumes past the link");
    assert_eq!(
        std::fs::read_to_string(&target).expect("the target"),
        "ORIGINAL"
    );
}

/// The resume of a stream-untar member refuses a symbolic link at the
/// member's place before it reads the link's target. Here the target is
/// larger than the member, so a resume that followed the link would start
/// again from the beginning instead of failing.
#[cfg(unix)]
#[test]
fn a_resume_refuses_a_symlink_before_it_reads_the_target() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{resume_point, UntarCheckpoint};

    /// The size of the member that the checkpoint is for.
    const MEMBER_SIZE: u64 = 10;

    let dir = TempDir::new().expect("could not create a download directory");
    let elsewhere = TempDir::new().expect("could not create a second directory");
    let target = elsewhere.path().join("large.dat");
    std::fs::write(&target, vec![b'x'; 2 * MEMBER_SIZE as usize])
        .expect("could not write the target");
    let link = dir.path().join("member.dat");
    std::os::unix::fs::symlink(&target, &link).expect("could not make the link");
    let checkpoint = UntarCheckpoint {
        unpack_path: dir.path().to_path_buf(),
        data_pos: 0,
        hasher: Sha1::new(),
        out_path: Some(link.clone()),
        size: MEMBER_SIZE,
        done: Rc::new(RefCell::new(Default::default())),
        done_count: 0,
    };

    let result = resume_point(&checkpoint, &root_of(&dir), "[test]");

    assert!(
        matches!(&result, Err(MwaAsvoError::SymlinkInDownloadDir { path }) if *path == link),
        "the link should be refused"
    );
}

/// The payload used by the resume tests, and where a partial file stops.
const RESUME_PAYLOAD: &str = "giant-squid integration test payload";
const RESUME_SPLIT: usize = 12;

#[test]
fn a_partial_file_is_resumed_from_where_it_stopped() {
    let env = TestEnv::with_session();
    let (head, tail) = RESUME_PAYLOAD.split_at(RESUME_SPLIT);
    let file = env.server.mock(|when, then| {
        when.method(GET)
            .path(DOWNLOAD_PATH)
            .header("range", format!("bytes={RESUME_SPLIT}-").as_str());
        then.status(206).body(tail);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        RESUME_PAYLOAD.len() as u64,
        &sha1_hex(RESUME_PAYLOAD.as_bytes()),
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    std::fs::write(dir.path().join(DOWNLOAD_FILE), head).expect("could not seed a partial file");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the resumed download should succeed");

    assert_eq!(file.calls(), 1, "the range request should be made once");
    let written = std::fs::read_to_string(dir.path().join(DOWNLOAD_FILE))
        .expect("the file should still be there");
    // Also proves the hash was checked against the assembled file: the
    // expected hash covers the whole payload, but only the tail was fetched.
    assert_eq!(written, RESUME_PAYLOAD);
}

/// A resumed `--keep-tar` file joins bytes from two runs, so it is checked
/// even without a hash check. The partial file has the wrong contents, so
/// only a check of the assembled file can find the error.
#[test]
fn without_a_hash_check_a_resumed_keep_tar_file_is_still_checked() {
    let env = TestEnv::with_session();
    let (head, tail) = RESUME_PAYLOAD.split_at(RESUME_SPLIT);
    env.server.mock(|when, then| {
        when.method(GET)
            .path(DOWNLOAD_PATH)
            .header("range", format!("bytes={RESUME_SPLIT}-").as_str());
        then.status(206).body(tail);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        RESUME_PAYLOAD.len() as u64,
        &sha1_hex(RESUME_PAYLOAD.as_bytes()),
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    std::fs::write(dir.path().join(DOWNLOAD_FILE), "x".repeat(head.len()))
        .expect("could not seed a partial file");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;
    opts.hash = false;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the wrong partial file should fail the hash check");

    assert!(
        matches!(err, MwaAsvoError::HashMismatch { .. }),
        "got {err:?}"
    );
}

/// A complete `--keep-tar` file that cannot be read for the hash check is an
/// error, and the file is not emptied: it may be correct. Before, the read
/// error counted as a hash mismatch and the file was downloaded again.
#[cfg(unix)]
#[test]
fn a_complete_file_that_cannot_be_read_is_not_emptied() {
    use std::os::unix::fs::PermissionsExt;

    /// Write only: the hash check cannot read the file, a download can write it.
    const WRITE_ONLY: u32 = 0o200;

    let env = TestEnv::with_session();
    let requests = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(RESUME_PAYLOAD);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        RESUME_PAYLOAD.len() as u64,
        &sha1_hex(RESUME_PAYLOAD.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let file = dir.path().join(DOWNLOAD_FILE);
    std::fs::write(&file, RESUME_PAYLOAD).expect("could not seed a complete file");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(WRITE_ONLY))
        .expect("could not make the file write-only");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the read error should fail the download");

    assert!(matches!(err, MwaAsvoError::IO(_)), "got {err:?}");
    assert_eq!(requests.calls(), 0, "nothing should have been fetched");
    assert_eq!(
        std::fs::metadata(&file).expect("the file").len(),
        RESUME_PAYLOAD.len() as u64,
        "the file should not be emptied"
    );
}

#[test]
fn a_complete_and_verified_file_is_not_fetched_again() {
    let env = TestEnv::with_session();
    let requests = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(500).body("should not have been asked for");
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        RESUME_PAYLOAD.len() as u64,
        &sha1_hex(RESUME_PAYLOAD.as_bytes()),
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    std::fs::write(dir.path().join(DOWNLOAD_FILE), RESUME_PAYLOAD)
        .expect("could not seed a complete file");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("an already-complete file should be a no-op");

    assert_eq!(requests.calls(), 0, "nothing should have been fetched");
}

#[test]
fn a_complete_file_with_the_wrong_contents_is_fetched_again() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(RESUME_PAYLOAD);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        RESUME_PAYLOAD.len() as u64,
        &sha1_hex(RESUME_PAYLOAD.as_bytes()),
    )]);

    // Right length, wrong bytes: the size check passes but the hash won't.
    let corrupt = "X".repeat(RESUME_PAYLOAD.len());
    let dir = TempDir::new().expect("could not create a download directory");
    std::fs::write(dir.path().join(DOWNLOAD_FILE), &corrupt)
        .expect("could not seed a corrupt file");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should restart and succeed");

    assert_eq!(file.calls(), 1);
    let written = std::fs::read_to_string(dir.path().join(DOWNLOAD_FILE))
        .expect("the file should be rewritten");
    // Truncated rather than appended to, so no doubled length.
    assert_eq!(written, RESUME_PAYLOAD);
}

/// Seed `contents` as the keep-tar output file, then download with
/// `--no-resume`, from a server that sends the whole file only when it is
/// asked for without a range. Returns the number of whole-file requests and
/// what is on disk afterwards.
fn keep_tar_no_resume_download(contents: &[u8]) -> (usize, String) {
    let env = TestEnv::with_session();
    let whole = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH).header_missing("range");
        then.status(200).body(RESUME_PAYLOAD);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        RESUME_PAYLOAD.len() as u64,
        &sha1_hex(RESUME_PAYLOAD.as_bytes()),
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    std::fs::write(dir.path().join(DOWNLOAD_FILE), contents).expect("could not seed a file");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;
    opts.no_resume = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    let written =
        std::fs::read_to_string(dir.path().join(DOWNLOAD_FILE)).expect("the file should be there");
    (whole.calls(), written)
}

#[test]
fn a_partial_file_is_downloaded_again_when_no_resume_is_set() {
    let (head, _) = RESUME_PAYLOAD.split_at(RESUME_SPLIT);

    let (whole_requests, written) = keep_tar_no_resume_download(head.as_bytes());

    assert_eq!(
        whole_requests, 1,
        "the whole file should be fetched, without a range"
    );
    assert_eq!(written, RESUME_PAYLOAD);
}

#[test]
fn a_complete_and_verified_file_is_skipped_when_no_resume_is_set() {
    let (whole_requests, written) = keep_tar_no_resume_download(RESUME_PAYLOAD.as_bytes());

    assert_eq!(whole_requests, 0, "nothing should have been fetched");
    assert_eq!(written, RESUME_PAYLOAD);
}

#[test]
fn a_complete_file_with_the_wrong_contents_is_downloaded_again_when_no_resume_is_set() {
    let wrong = "x".repeat(RESUME_PAYLOAD.len());

    let (whole_requests, written) = keep_tar_no_resume_download(wrong.as_bytes());

    assert_eq!(whole_requests, 1);
    assert_eq!(written, RESUME_PAYLOAD);
}

#[test]
fn a_file_larger_than_the_download_is_downloaded_again() {
    let env = TestEnv::with_session();
    let whole = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH).header_missing("range");
        then.status(200).body(RESUME_PAYLOAD);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        RESUME_PAYLOAD.len() as u64,
        &sha1_hex(RESUME_PAYLOAD.as_bytes()),
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let larger = format!("{RESUME_PAYLOAD} and more");
    std::fs::write(dir.path().join(DOWNLOAD_FILE), larger).expect("could not seed a file");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    assert_eq!(whole.calls(), 1);
    let written =
        std::fs::read_to_string(dir.path().join(DOWNLOAD_FILE)).expect("the file should be there");
    assert_eq!(
        written, RESUME_PAYLOAD,
        "the file should be replaced, not appended to"
    );
}

/// A server may ignore a range request and answer 200 with the whole file.
/// Appending that to a partial file would corrupt it, so the download has to
/// start again.
#[test]
fn a_server_that_ignores_the_range_request_restarts_the_download() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(RESUME_PAYLOAD);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        RESUME_PAYLOAD.len() as u64,
        &sha1_hex(RESUME_PAYLOAD.as_bytes()),
    )]);

    let (head, _) = RESUME_PAYLOAD.split_at(RESUME_SPLIT);
    let dir = TempDir::new().expect("could not create a download directory");
    std::fs::write(dir.path().join(DOWNLOAD_FILE), head).expect("could not seed a partial file");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the restarted download should succeed");

    assert_eq!(file.calls(), 1);
    let written = std::fs::read_to_string(dir.path().join(DOWNLOAD_FILE))
        .expect("the file should be rewritten");
    assert_eq!(
        written, RESUME_PAYLOAD,
        "the partial bytes must not be left in front of the full file"
    );
}

// ---------------------------------------------------------------------------
// Stopping a download (DownloadOptions::should_stop)
// ---------------------------------------------------------------------------

/// A download stopped before its first chunk ends with `Interrupted`.
#[test]
fn a_download_stops_when_the_caller_asks() {
    let env = TestEnv::with_session();
    let payload = "giant-squid integration test payload";
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        payload.len() as u64,
        &sha1_hex(payload.as_bytes()),
    )]);

    let asked = std::sync::atomic::AtomicUsize::new(0);
    let stop = || {
        asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        true
    };
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;
    opts.should_stop = Some(&stop);

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the download should stop");

    assert!(matches!(err, MwaAsvoError::Interrupted), "got {err:?}");
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "a stop is not retried"
    );
}

/// A download that the caller lets run is not affected by the hook.
#[test]
fn a_download_that_is_not_stopped_completes() {
    let env = TestEnv::with_session();
    let payload = "giant-squid integration test payload";
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        payload.len() as u64,
        &sha1_hex(payload.as_bytes()),
    )]);

    let asked = std::sync::atomic::AtomicUsize::new(0);
    let stop = || {
        asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        false
    };
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;
    opts.should_stop = Some(&stop);

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    assert!(asked.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    let written =
        std::fs::read(dir.path().join(DOWNLOAD_FILE)).expect("the file should be written");
    assert_eq!(written, payload.as_bytes());
}

/// A stop during the wait before a retry is seen within a short time, not
/// after the back-off interval.
#[test]
fn a_stop_ends_the_wait_before_a_retry() {
    /// Long enough that, without the stop, the test would wait many
    /// back-off intervals.
    const LONG_RETRY: std::time::Duration = std::time::Duration::from_secs(300);
    /// Far more than a stop takes, far less than LONG_RETRY.
    const MAX_STOP_TIME: std::time::Duration = std::time::Duration::from_secs(10);
    /// How many times the hook says "go on" before it says "stop". The
    /// hook is asked about every 100 ms while waiting, and the first
    /// back-off interval is at most 750 ms, so this lets at least one retry
    /// happen first.
    const CHECKS_BEFORE_STOP: usize = 15;

    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(500).body("transient server fault");
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        1,
        &sha1_hex(b"x"),
    )]);

    let asked = std::sync::atomic::AtomicUsize::new(0);
    let stop = || asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= CHECKS_BEFORE_STOP;
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;
    opts.retry_duration = LONG_RETRY;
    opts.should_stop = Some(&stop);

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let started = std::time::Instant::now();
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the download should stop");

    assert!(matches!(err, MwaAsvoError::Interrupted), "got {err:?}");
    assert!(file.calls() >= 2, "the transient failure was retried");
    assert!(
        started.elapsed() < MAX_STOP_TIME,
        "the stop took {:?}",
        started.elapsed()
    );
}

// ---------------------------------------------------------------------------
// Retries that carry on from a failed attempt
// ---------------------------------------------------------------------------
//
// A dropped connection cannot be made with the mock server, so these tests
// give the stream-untar code a reader that fails part way through, and then
// check what the next attempt does.

mod retries {
    use std::io::{self, Read};
    use std::path::Path;

    use httpmock::prelude::*;
    use sha1::Digest;
    use tempfile::TempDir;

    use super::{options, root_of, sha1_hex};
    use crate::mwa_asvo::api::openapi::{DeliveryDestination, JobDetailResponse};
    use crate::mwa_asvo::download::{
        create_file, is_network_read_error, network_error, resume_point, retry_class, try_download,
        try_download_untar, untar_stream_with_sidecar, NetworkReader, ResumePoint, Retry,
        RetryState, UntarCheckpoint,
    };
    use crate::mwa_asvo::{JobFile, JobState, MwaAsvoError, MwaAsvoJob};
    use crate::obs_id::ObsId;
    use crate::test_common::{TEST_JOB_ID, TEST_OBS_ID};
    use crate::test_config::job_type;

    /// The members of the test archive. Their sizes are not whole blocks,
    /// so each member has padding, and the middle one spans several blocks.
    const MEMBERS: [(&str, usize); 3] = [("a.dat", 1000), ("b.dat", 3000), ("c.dat", 700)];

    /// Where the data of `b.dat` starts: after the header of `a.dat` (one
    /// block), its data and padding (two blocks), and its own header.
    const B_DATA_POS: u64 = 4 * 512;

    /// Where the header of `c.dat` starts.
    const C_HEADER_POS: u64 = 10 * 512;

    /// The most bytes that the failing reader gives in one read, so that a
    /// member is written in several chunks before the failure.
    const READ_CHUNK: usize = 100;

    /// A small copy buffer, so that a failure leaves part of a member on disk.
    const TEST_BUFFER_SIZE: usize = 64;

    const LOG_PREFIX: &str = "test:";

    /// The contents of a member: ASCII digits, which differ from block to
    /// block so that a misplaced block shows.
    fn member_contents(size: usize) -> Vec<u8> {
        (0..size).map(|i| b'0' + (i % 10) as u8).collect()
    }

    /// A tar archive of [`MEMBERS`].
    fn test_archive() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, size) in MEMBERS {
            let mut header = tar::Header::new_gnu();
            header.set_size(size as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, name, member_contents(size).as_slice())
                .expect("could not build the test tar");
        }
        builder.into_inner().expect("could not finish the test tar")
    }

    /// Check that every member was written, whole, into `dir`.
    fn assert_members_written(dir: &TempDir) {
        for (name, size) in MEMBERS {
            let written =
                std::fs::read(dir.path().join(name)).expect("the member should be on disk");
            assert_eq!(
                written,
                member_contents(size),
                "{name} has the wrong contents"
            );
        }
    }

    /// A reader that gives `data` in small chunks, then fails with a reset
    /// connection at `fail_at`.
    struct FailingReader<'a> {
        data: &'a [u8],
        position: usize,
        fail_at: usize,
    }

    impl Read for FailingReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.position >= self.fail_at {
                return Err(io::Error::from(io::ErrorKind::ConnectionReset));
            }
            let n = buf.len().min(READ_CHUNK).min(self.fail_at - self.position);
            buf[..n].copy_from_slice(&self.data[self.position..self.position + n]);
            self.position += n;
            Ok(n)
        }
    }

    /// Run a first attempt that fails at `fail_at`, the way a dropped
    /// connection does, and return the checkpoint that it leaves.
    fn failed_first_attempt(archive: &[u8], fail_at: u64, dir: &TempDir) -> UntarCheckpoint {
        let dir_path = dir.path().display().to_string();
        let mut opts = options(&dir_path);
        opts.buffer_size = TEST_BUFFER_SIZE;
        let source = NetworkReader::new(
            FailingReader {
                data: archive,
                position: 0,
                fail_at: fail_at as usize,
            },
            None,
        );
        let mut checkpoint = None;

        let err = untar_stream_with_sidecar(
            source,
            ResumePoint::from_start(),
            &root_of(dir),
            LOG_PREFIX,
            &opts,
            &mut checkpoint,
            None,
        )
        .expect_err("the first attempt should fail");

        match &err {
            MwaAsvoError::IO(e) => assert!(is_network_read_error(e), "expected a network error"),
            other => panic!("expected an IO error, got {other:?}"),
        }
        checkpoint.expect("the first attempt should leave a checkpoint")
    }

    /// The file entry for `archive`, served from `url`.
    fn file_info(url: &str, archive: &[u8], sha1: &str) -> JobFile {
        JobFile {
            type_: DeliveryDestination::Acacia,
            url: Some(url.to_string()),
            path: None,
            size: archive.len() as i64,
            sha1: Some(sha1.to_string()),
            format: None,
        }
    }

    /// A ready job, for the functions that take one.
    fn ready_job() -> MwaAsvoJob {
        crate::test_config::mwa_asvo_job(
            ObsId::validate(TEST_OBS_ID.parse().expect("the test obsid is a number"))
                .expect("the test obsid should be valid"),
            JobDetailResponse {
                job_id: crate::MwaAsvoJobId::new(TEST_JOB_ID).expect("a test job ID is not zero"),
                obs_id: 0,
                job_type: job_type("visibility"),
                job_state: JobState::Completed,
                product: None,
                created: jiff::Timestamp::UNIX_EPOCH,
                started: None,
                completed: None,
                modified: None,
                error_code: None,
                error_text: None,
                user_id: 1,
                first_name: "Test".to_string(),
                last_name: "User".to_string(),
                job_params: Default::default(),
            },
        )
    }

    #[test]
    fn a_retry_carries_on_inside_the_member_that_the_failure_stopped() {
        let archive = test_archive();
        let dir = TempDir::new().expect("could not create a download directory");
        let fail_at = B_DATA_POS + 1234;

        let checkpoint = failed_first_attempt(&archive, fail_at, &dir);
        assert_eq!(checkpoint.data_pos, B_DATA_POS);
        assert_eq!(checkpoint.size, 3000);

        let resume = resume_point(&checkpoint, &root_of(&dir), LOG_PREFIX).expect("a resume point");
        let on_disk = std::fs::metadata(dir.path().join("b.dat"))
            .expect("b.dat should be partly written")
            .len();
        assert!(on_disk > 0, "part of b.dat should be on disk");
        assert_eq!(resume.start, B_DATA_POS + on_disk);
        assert!(resume.start <= fail_at);

        let dir_path = dir.path().display().to_string();
        let mut checkpoint = Some(checkpoint);
        let start = resume.start as usize;
        let hasher = untar_stream_with_sidecar(
            &archive[start..],
            resume,
            &root_of(&dir),
            LOG_PREFIX,
            &options(&dir_path),
            &mut checkpoint,
            None,
        )
        .expect("the retry should succeed");

        assert_members_written(&dir);
        // The retry only fetched the tail, but the hash covers the archive.
        assert_eq!(
            crate::helpers::to_hex(&hasher.finalize()),
            sha1_hex(&archive)
        );
    }

    #[test]
    fn a_retry_after_a_failure_between_members_starts_after_the_finished_member() {
        let archive = test_archive();
        let dir = TempDir::new().expect("could not create a download directory");
        // Inside the header of c.dat: b.dat is finished, c.dat has not started.
        let fail_at = C_HEADER_POS + 100;

        let checkpoint = failed_first_attempt(&archive, fail_at, &dir);
        assert_eq!(checkpoint.data_pos, B_DATA_POS);

        let resume = resume_point(&checkpoint, &root_of(&dir), LOG_PREFIX).expect("a resume point");
        assert_eq!(resume.start, B_DATA_POS + 3000);

        let dir_path = dir.path().display().to_string();
        let mut checkpoint = Some(checkpoint);
        let start = resume.start as usize;
        let hasher = untar_stream_with_sidecar(
            &archive[start..],
            resume,
            &root_of(&dir),
            LOG_PREFIX,
            &options(&dir_path),
            &mut checkpoint,
            None,
        )
        .expect("the retry should succeed");

        assert_members_written(&dir);
        assert_eq!(
            crate::helpers::to_hex(&hasher.finalize()),
            sha1_hex(&archive)
        );
    }

    #[test]
    fn a_retry_asks_the_server_for_the_rest_of_the_archive() {
        let archive = test_archive();
        let dir = TempDir::new().expect("could not create a download directory");
        let mut checkpoint = Some(failed_first_attempt(&archive, B_DATA_POS + 1234, &dir));
        let start = resume_point(checkpoint.as_ref().unwrap(), &root_of(&dir), LOG_PREFIX)
            .expect("a resume point")
            .start;

        let server = MockServer::start();
        let tail = server.mock(|when, then| {
            when.method(GET)
                .path("/archive.tar")
                .header("range", format!("bytes={start}-").as_str());
            then.status(206).body(&archive[start as usize..]);
        });
        let url = server.url("/archive.tar");
        let dir_path = dir.path().display().to_string();

        try_download_untar(
            &reqwest::blocking::Client::new(),
            &url,
            &file_info(&url, &archive, &sha1_hex(&archive)),
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &root_of(&dir),
            dir.path(),
            LOG_PREFIX,
            &options(&dir_path),
            &sha1_hex(&archive),
            &mut checkpoint,
        )
        .expect("the retry should succeed and match the hash");

        assert_eq!(tail.calls(), 1, "the range request should be made once");
        assert_members_written(&dir);
        assert!(
            checkpoint.is_none(),
            "a finished download keeps no checkpoint"
        );
    }

    #[test]
    fn a_retry_starts_again_when_the_server_sends_the_whole_archive() {
        let archive = test_archive();
        let dir = TempDir::new().expect("could not create a download directory");
        let mut checkpoint = Some(failed_first_attempt(&archive, B_DATA_POS + 1234, &dir));

        let server = MockServer::start();
        let whole = server.mock(|when, then| {
            when.method(GET).path("/archive.tar");
            then.status(200).body(&archive);
        });
        let url = server.url("/archive.tar");
        let dir_path = dir.path().display().to_string();

        try_download_untar(
            &reqwest::blocking::Client::new(),
            &url,
            &file_info(&url, &archive, &sha1_hex(&archive)),
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &root_of(&dir),
            dir.path(),
            LOG_PREFIX,
            &options(&dir_path),
            &sha1_hex(&archive),
            &mut checkpoint,
        )
        .expect("the download should start again and succeed");

        assert_eq!(whole.calls(), 1);
        assert_members_written(&dir);
    }

    #[test]
    fn a_stream_untar_hash_mismatch_makes_the_retry_start_again() {
        let archive = test_archive();
        let dir = TempDir::new().expect("could not create a download directory");
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/archive.tar");
            then.status(200).body(&archive);
        });
        let url = server.url("/archive.tar");
        let dir_path = dir.path().display().to_string();
        let wrong_hash = sha1_hex(b"not the archive");
        let mut checkpoint = None;

        let err = try_download_untar(
            &reqwest::blocking::Client::new(),
            &url,
            &file_info(&url, &archive, &wrong_hash),
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &root_of(&dir),
            dir.path(),
            LOG_PREFIX,
            &options(&dir_path),
            &wrong_hash,
            &mut checkpoint,
        )
        .expect_err("the hash should not match");

        assert!(
            matches!(err, MwaAsvoError::HashMismatch { .. }),
            "got {err:?}"
        );
        assert!(
            checkpoint.is_none(),
            "the retry must fetch the whole archive"
        );
    }

    /// `--skip-hash` skips the check of a download that runs from start to
    /// end in one attempt.
    #[test]
    fn without_a_hash_check_a_new_download_is_not_checked() {
        let archive = test_archive();
        let dir = TempDir::new().expect("could not create a download directory");
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/archive.tar");
            then.status(200).body(&archive);
        });
        let url = server.url("/archive.tar");
        let dir_path = dir.path().display().to_string();
        let wrong_hash = sha1_hex(b"not the archive");
        let mut opts = options(&dir_path);
        opts.hash = false;
        let mut checkpoint = None;

        try_download_untar(
            &reqwest::blocking::Client::new(),
            &url,
            &file_info(&url, &archive, &wrong_hash),
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &root_of(&dir),
            dir.path(),
            LOG_PREFIX,
            &opts,
            &wrong_hash,
            &mut checkpoint,
        )
        .expect("a new download without a hash check should not be checked");

        assert_members_written(&dir);
    }

    /// A retry joins the bytes of two attempts, so it is checked even without
    /// a hash check. The part of `b.dat` that the first attempt wrote is
    /// changed, so only a check that reads it back can find the error.
    #[test]
    fn without_a_hash_check_a_retry_is_still_checked() {
        let archive = test_archive();
        let dir = TempDir::new().expect("could not create a download directory");
        let mut checkpoint = Some(failed_first_attempt(&archive, B_DATA_POS + 1234, &dir));
        let partial = dir.path().join("b.dat");
        let written = std::fs::read(&partial).expect("the first attempt wrote part of b.dat");
        assert!(!written.is_empty(), "the test needs part of b.dat on disk");
        std::fs::write(&partial, vec![b'x'; written.len()]).expect("could not change b.dat");
        let start = B_DATA_POS as usize + written.len();

        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET)
                .path("/archive.tar")
                .header("range", format!("bytes={start}-").as_str());
            then.status(206).body(&archive[start..]);
        });
        let url = server.url("/archive.tar");
        let dir_path = dir.path().display().to_string();
        let mut opts = options(&dir_path);
        opts.hash = false;

        let err = try_download_untar(
            &reqwest::blocking::Client::new(),
            &url,
            &file_info(&url, &archive, &sha1_hex(&archive)),
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &root_of(&dir),
            dir.path(),
            LOG_PREFIX,
            &opts,
            &sha1_hex(&archive),
            &mut checkpoint,
        )
        .expect_err("the changed bytes should fail the hash check");

        assert!(
            matches!(err, MwaAsvoError::HashMismatch { .. }),
            "got {err:?}"
        );
    }

    #[test]
    fn a_keep_tar_retry_resumes_its_own_partial_file_when_no_resume_is_set() {
        let payload = member_contents(1000);
        let split = 400;
        let dir = TempDir::new().expect("could not create a download directory");
        let out_path = dir.path().join("archive.tar");
        // What the failed first attempt of this download wrote.
        std::fs::write(&out_path, &payload[..split]).expect("could not seed a partial file");

        let server = MockServer::start();
        let tail = server.mock(|when, then| {
            when.method(GET)
                .path("/archive.tar")
                .header("range", format!("bytes={split}-").as_str());
            then.status(206).body(&payload[split..]);
        });
        let url = server.url("/archive.tar");
        let dir_path = dir.path().display().to_string();
        let mut opts = options(&dir_path);
        opts.keep_tar = true;
        opts.no_resume = true;
        let mut retry_state = RetryState {
            wrote_tar: true,
            untar_checkpoint: None,
        };

        try_download(
            &reqwest::blocking::Client::new(),
            &url,
            &file_info(&url, &payload, &sha1_hex(&payload)),
            &ready_job(),
            &root_of(&dir),
            &out_path,
            LOG_PREFIX,
            &opts,
            &mut retry_state,
        )
        .expect("the retry should resume the file and match the hash");

        assert_eq!(tail.calls(), 1, "the range request should be made once");
        assert_eq!(std::fs::read(&out_path).expect("the file"), payload);
    }

    /// A server that sends more than the file does not make a keep-tar
    /// download write more than the file.
    #[test]
    fn a_keep_tar_download_reads_no_more_than_the_file() {
        let payload = member_contents(1000);
        let mut body = payload.clone();
        body.extend_from_slice(&[b'x'; 5000]);
        let dir = TempDir::new().expect("could not create a download directory");
        let out_path = dir.path().join("archive.tar");
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/archive.tar");
            then.status(200).body(&body);
        });
        let url = server.url("/archive.tar");
        let dir_path = dir.path().display().to_string();
        let mut opts = options(&dir_path);
        opts.keep_tar = true;

        try_download(
            &reqwest::blocking::Client::new(),
            &url,
            &file_info(&url, &payload, &sha1_hex(&payload)),
            &ready_job(),
            &root_of(&dir),
            &out_path,
            LOG_PREFIX,
            &opts,
            &mut RetryState::default(),
        )
        .expect("the file should be downloaded and match the hash");

        assert_eq!(std::fs::read(&out_path).expect("the file"), payload);
    }

    /// A server that sends more than the archive does not make a
    /// stream-untar download read more than the archive.
    #[test]
    fn a_stream_untar_download_reads_no_more_than_the_archive() {
        let archive = test_archive();
        let mut body = archive.clone();
        body.extend_from_slice(&[b'x'; 5000]);
        let dir = TempDir::new().expect("could not create a download directory");
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/archive.tar");
            then.status(200).body(&body);
        });
        let url = server.url("/archive.tar");
        let dir_path = dir.path().display().to_string();

        try_download_untar(
            &reqwest::blocking::Client::new(),
            &url,
            &file_info(&url, &archive, &sha1_hex(&archive)),
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &root_of(&dir),
            dir.path(),
            LOG_PREFIX,
            &options(&dir_path),
            &sha1_hex(&archive),
            &mut None,
        )
        .expect("the archive should be unpacked and match the hash");

        assert_members_written(&dir);
    }

    /// A range answer that is shorter than the range is refused.
    #[test]
    fn a_range_answer_shorter_than_the_range_is_refused() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/archive.tar");
            then.status(206).body(vec![b'x'; 100]);
        });
        let url = server.url("/archive.tar");
        let client = reqwest::blocking::Client::new();
        let local = std::cell::RefCell::new(None);
        let mut reader = crate::mwa_asvo::download::SpliceReader {
            http_client: &client,
            url: &url,
            job_id: crate::test_config::TEST_MWA_ASVO_JOB_ID,
            archive_size: 10 * 1024 * 1024,
            position: 0,
            window_start: 0,
            window: Vec::new(),
            local: &local,
        };

        let err = reader
            .fetch_window()
            .expect_err("the short answer should be refused");

        assert!(err.to_string().ends_with("the server sent 100"), "{err}");
    }

    /// A range answer that is longer than the range is refused, and is not
    /// read whole.
    #[test]
    fn a_range_answer_longer_than_the_range_is_refused() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/archive.tar");
            then.status(206).body(vec![b'x'; 3 * 1024 * 1024]);
        });
        let url = server.url("/archive.tar");
        let client = reqwest::blocking::Client::new();
        let local = std::cell::RefCell::new(None);
        let mut reader = crate::mwa_asvo::download::SpliceReader {
            http_client: &client,
            url: &url,
            job_id: crate::test_config::TEST_MWA_ASVO_JOB_ID,
            archive_size: 10 * 1024 * 1024,
            position: 0,
            window_start: 0,
            window: Vec::new(),
            local: &local,
        };

        let err = reader
            .fetch_window()
            .expect_err("the long answer should be refused");

        assert!(err.to_string().contains("more than"), "{err}");
        assert!(reader.window.is_empty());
    }

    #[test]
    fn a_download_that_ends_before_its_length_is_a_network_error() {
        let mut reader = NetworkReader::new(&b"abc"[..], Some(10));

        let err = reader
            .read_to_end(&mut Vec::new())
            .expect_err("a short download should fail");

        assert!(is_network_read_error(&err));
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_failed_read_of_the_download_is_retried_but_a_disk_error_is_not() {
        let network = MwaAsvoError::IO(network_error(io::Error::from(
            io::ErrorKind::ConnectionReset,
        )));
        let disk = MwaAsvoError::IO(io::Error::from(io::ErrorKind::PermissionDenied));

        assert!(matches!(
            retry_class(network, crate::test_config::TEST_MWA_ASVO_JOB_ID),
            Retry::Transient(_)
        ));
        assert!(matches!(
            retry_class(disk, crate::test_config::TEST_MWA_ASVO_JOB_ID),
            Retry::Permanent(_)
        ));
    }

    /// Like another disk error, a file that cannot be created is not
    /// retried, and the error says which path it was.
    #[test]
    fn a_file_that_cannot_be_created_is_not_retried_and_names_the_path() {
        let dir = TempDir::new().expect("could not create a download directory");
        let path = Path::new("/no/such/directory/file.dat");

        let error = create_file(&root_of(&dir), path).expect_err("the directory does not exist");

        assert!(
            error.to_string().contains("/no/such/directory/file.dat"),
            "message: {error}"
        );
        assert!(matches!(
            retry_class(error, crate::test_config::TEST_MWA_ASVO_JOB_ID),
            Retry::Permanent(_)
        ));
    }

    #[test]
    fn a_network_error_shows_as_the_error_that_it_wraps() {
        let inner = io::Error::new(io::ErrorKind::ConnectionReset, "connection reset by peer");
        let shown = inner.to_string();

        assert_eq!(network_error(inner).to_string(), shown);
    }
}

// ---------------------------------------------------------------------------
// The retry window after an attempt that made progress
// ---------------------------------------------------------------------------

mod retry_window {
    use std::cell::Cell;
    use std::time::Duration;

    use super::options;
    use crate::mwa_asvo::download::{retry_unless_stopped, Retry};
    use crate::mwa_asvo::retry::Backoff;
    use crate::mwa_asvo::MwaAsvoError;
    use crate::test_config::job_id;

    /// The retry window of these tests. The first wait (0.25 s to 0.75 s)
    /// fits in it.
    const RETRY_DURATION: Duration = Duration::from_millis(800);
    /// How long each failed attempt takes. Two attempts and a wait take
    /// longer than [`RETRY_DURATION`].
    const ATTEMPT_TIME: Duration = Duration::from_millis(600);
    /// The attempt that succeeds, if the retries get to it.
    const SUCCEEDING_ATTEMPT: u32 = 3;

    /// Run attempts that each take [`ATTEMPT_TIME`], make progress and fail
    /// with `error` until the [`SUCCEEDING_ATTEMPT`]. The result and the
    /// number of attempts.
    fn run(error: impl Fn() -> MwaAsvoError) -> (Result<(), MwaAsvoError>, u32) {
        let dir = std::env::temp_dir().display().to_string();
        let opts = options(&dir);
        let attempts = Cell::new(0);
        let op = || {
            attempts.set(attempts.get() + 1);
            if attempts.get() == SUCCEEDING_ATTEMPT {
                return Ok(());
            }
            std::thread::sleep(ATTEMPT_TIME);
            Err(Retry::Transient(error()))
        };

        let result = retry_unless_stopped(Backoff::new(RETRY_DURATION), op, || true, &opts);
        (result, attempts.get())
    }

    /// A failure after progress has the whole retry window again, so a long
    /// download that drops is retried. Before, the window ran from the first
    /// attempt, and the second failure gave up.
    #[test]
    fn a_failure_after_progress_has_the_whole_retry_window_again() {
        let (result, attempts) = run(|| MwaAsvoError::NoUrl { job_id: job_id(1) });

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(attempts, SUCCEEDING_ATTEMPT);
    }

    /// A hash mismatch is not progress: the bytes were wrong. A file that is
    /// wrong on the server is not fetched again for ever.
    #[test]
    fn a_hash_mismatch_does_not_start_the_retry_window_again() {
        let mismatch = || MwaAsvoError::HashMismatch {
            job_id: job_id(1),
            file: "a.tar".to_string(),
            calculated_hash: "aa".to_string(),
            expected_hash: "bb".to_string(),
        };

        let (result, attempts) = run(mismatch);

        assert!(
            matches!(result, Err(MwaAsvoError::HashMismatch { .. })),
            "{result:?}"
        );
        assert!(attempts < SUCCEEDING_ATTEMPT, "{attempts} attempts");
    }
}

// ---------------------------------------------------------------------------
// A new run that carries on from the files of an earlier run
// ---------------------------------------------------------------------------

mod reruns {
    use std::time::Duration;

    use httpmock::prelude::*;
    use tempfile::TempDir;

    use super::{options, ready_job_serving, sha1_hex, DOWNLOAD_PATH};
    use crate::mwa_asvo::download::EARLIER_FILES_WINDOW;
    use crate::mwa_asvo::{MwaAsvoClient, MwaAsvoError};
    use crate::test_common::*;
    use crate::test_config::client_config;

    /// The members of the test archive. `b.dat` is larger than one range of
    /// the check, so that the check needs more than one request.
    const MEMBERS: [(&str, usize); 3] = [("a.dat", 1000), ("b.dat", 150_000), ("c.dat", 700)];

    /// How much of `b.dat` a partly written file holds.
    const PARTIAL_B: u64 = 40_000;

    /// Long enough for one retry after a hash mismatch.
    const ONE_RETRY: Duration = Duration::from_secs(30);

    fn member_contents(size: usize) -> Vec<u8> {
        (0..size).map(|i| b'0' + (i % 10) as u8).collect()
    }

    fn test_archive() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, size) in MEMBERS {
            let mut header = tar::Header::new_gnu();
            header.set_size(size as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, name, member_contents(size).as_slice())
                .expect("could not build the test tar");
        }
        builder.into_inner().expect("could not finish the test tar")
    }

    /// The archive offset of each member's first data byte, in order.
    fn data_positions(archive: &[u8]) -> Vec<u64> {
        let mut tar = tar::Archive::new(archive);
        tar.entries()
            .expect("the test tar should be readable")
            .map(|entry| entry.expect("a test tar entry").raw_file_position())
            .collect()
    }

    /// The `Range` value of a closed range request of the check.
    fn window(start: u64, archive: &[u8]) -> String {
        let end = (start + EARLIER_FILES_WINDOW).min(archive.len() as u64);
        format!("bytes={start}-{}", end - 1)
    }

    /// Write members into `dir` as an earlier run would have.
    fn write_members(dir: &TempDir, names: &[&str]) {
        for (name, size) in MEMBERS {
            if names.contains(&name) {
                std::fs::write(dir.path().join(name), member_contents(size))
                    .expect("could not write a member");
            }
        }
    }

    fn assert_members_written(dir: &TempDir) {
        for (name, size) in MEMBERS {
            let written =
                std::fs::read(dir.path().join(name)).expect("the member should be on disk");
            assert_eq!(
                written,
                member_contents(size),
                "{name} has the wrong contents"
            );
        }
    }

    /// A test environment whose ready job serves `archive`.
    fn env_serving(archive: &[u8]) -> TestEnv {
        let env = TestEnv::with_session();
        env.mock_get_jobs(vec![ready_job_serving(
            &env.server.url(DOWNLOAD_PATH),
            archive.len() as u64,
            &sha1_hex(archive),
        )]);
        env
    }

    /// Mock one closed range request of the check.
    fn mock_window<'a>(env: &'a TestEnv, start: u64, archive: &[u8]) -> httpmock::Mock<'a> {
        let end = (start + EARLIER_FILES_WINDOW).min(archive.len() as u64);
        env.server.mock(|when, then| {
            when.method(GET)
                .path(DOWNLOAD_PATH)
                .header("range", window(start, archive).as_str());
            then.status(206)
                .body(&archive[start as usize..end as usize]);
        })
    }

    /// Mock the open-ended range request of the download itself.
    fn mock_rest<'a>(env: &'a TestEnv, start: u64, archive: &[u8]) -> httpmock::Mock<'a> {
        env.server.mock(|when, then| {
            when.method(GET)
                .path(DOWNLOAD_PATH)
                .header("range", format!("bytes={start}-").as_str());
            then.status(206).body(&archive[start as usize..]);
        })
    }

    /// Mock a request for the whole archive.
    fn mock_whole<'a>(env: &'a TestEnv, archive: &[u8]) -> httpmock::Mock<'a> {
        env.server.mock(|when, then| {
            when.method(GET).path(DOWNLOAD_PATH).header_missing("range");
            then.status(200).body(archive);
        })
    }

    fn download(
        env: &TestEnv,
        dir: &TempDir,
        configure: impl FnOnce(&mut crate::mwa_asvo::DownloadOptions),
    ) -> Result<(), MwaAsvoError> {
        let dir_path = dir.path().display().to_string();
        let mut opts = options(&dir_path);
        configure(&mut opts);
        let client = MwaAsvoClient::new(client_config(env)).expect("client should be created");
        client
            .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
            .map(|_| ())
    }

    #[test]
    fn a_rerun_fetches_only_the_members_that_are_not_on_disk() {
        let archive = test_archive();
        let data = data_positions(&archive);
        let b_end = data[1] + 150_000;
        let env = env_serving(&archive);
        let first = mock_window(&env, 0, &archive);
        let after_b = mock_window(&env, b_end, &archive);
        let rest = mock_rest(&env, data[2], &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        write_members(&dir, &["a.dat", "b.dat"]);

        download(&env, &dir, |_| {}).expect("the rerun should succeed and match the hash");

        assert_eq!(first.calls(), 1);
        assert_eq!(after_b.calls(), 1, "b.dat's data should come from disk");
        assert_eq!(rest.calls(), 1, "only c.dat should be fetched");
        assert_members_written(&dir);
    }

    /// A member that is a symbolic link after members that are on disk fails
    /// the download. Before, the check of the files on disk stopped at the
    /// link and the download skipped the member's data.
    #[cfg(unix)]
    #[test]
    fn a_rerun_with_a_symlinked_member_on_disk_refuses_it() {
        let archive = test_archive();
        let data = data_positions(&archive);
        let env = env_serving(&archive);
        mock_window(&env, 0, &archive);
        mock_window(&env, data[1] + 150_000, &archive);
        let after_b = mock_rest(&env, data[2], &archive);
        mock_whole(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        let elsewhere = TempDir::new().expect("could not create a second directory");
        let target = elsewhere.path().join("victim");
        std::fs::write(&target, "ORIGINAL").expect("could not write the target");
        write_members(&dir, &["a.dat", "b.dat"]);
        std::os::unix::fs::symlink(&target, dir.path().join("c.dat"))
            .expect("could not make the link");

        let result = download(&env, &dir, |_| {});

        assert!(
            matches!(result, Err(MwaAsvoError::SymlinkInDownloadDir { .. })),
            "the link should be refused: {result:?}"
        );
        assert_eq!(
            after_b.calls(),
            0,
            "the download does not resume past the link"
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("the target"),
            "ORIGINAL"
        );
    }

    #[test]
    fn a_rerun_carries_on_inside_a_partly_written_file() {
        let archive = test_archive();
        let data = data_positions(&archive);
        let env = env_serving(&archive);
        let first = mock_window(&env, 0, &archive);
        let rest = mock_rest(&env, data[1] + PARTIAL_B, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        write_members(&dir, &["a.dat"]);
        std::fs::write(
            dir.path().join("b.dat"),
            &member_contents(150_000)[..PARTIAL_B as usize],
        )
        .expect("could not write a partial member");

        download(&env, &dir, |_| {}).expect("the rerun should succeed and match the hash");

        assert_eq!(first.calls(), 1);
        assert_eq!(rest.calls(), 1);
        assert_members_written(&dir);
    }

    #[test]
    fn a_rerun_with_every_member_on_disk_fetches_only_the_end_of_the_archive() {
        let archive = test_archive();
        let data = data_positions(&archive);
        let env = env_serving(&archive);
        let first = mock_window(&env, 0, &archive);
        let after_b = mock_window(&env, data[1] + 150_000, &archive);
        let end = mock_rest(&env, data[2] + 700, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        write_members(&dir, &["a.dat", "b.dat", "c.dat"]);

        download(&env, &dir, |_| {}).expect("the rerun should succeed and match the hash");

        assert_eq!(first.calls(), 1);
        assert_eq!(after_b.calls(), 1);
        assert_eq!(
            end.calls(),
            1,
            "only the padding and end blocks should be fetched"
        );
        assert_members_written(&dir);
    }

    #[test]
    fn a_rerun_with_a_wrong_file_on_disk_fetches_the_whole_archive_again() {
        let archive = test_archive();
        let data = data_positions(&archive);
        let env = env_serving(&archive);
        mock_window(&env, 0, &archive);
        let rest = mock_rest(&env, data[1], &archive);
        let whole = mock_whole(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        // The right size, the wrong contents.
        std::fs::write(dir.path().join("a.dat"), vec![b'x'; 1000]).expect("could not write a.dat");

        download(&env, &dir, |opts| opts.retry_duration = ONE_RETRY)
            .expect("the retry should fetch the whole archive and succeed");

        assert_eq!(rest.calls(), 1, "the first attempt used the file on disk");
        assert_eq!(whole.calls(), 1, "the retry fetched the whole archive");
        assert_members_written(&dir);
    }

    #[test]
    fn a_rerun_with_no_resume_set_fetches_the_whole_archive() {
        let archive = test_archive();
        let env = env_serving(&archive);
        let first = mock_window(&env, 0, &archive);
        let whole = mock_whole(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        write_members(&dir, &["a.dat", "b.dat"]);

        download(&env, &dir, |opts| opts.no_resume = true).expect("the download should succeed");

        assert_eq!(
            first.calls(),
            0,
            "no files from an earlier run are looked for"
        );
        assert_eq!(whole.calls(), 1);
        assert_members_written(&dir);
    }

    #[test]
    fn a_directory_without_files_of_the_archive_costs_one_small_request() {
        let archive = test_archive();
        let env = env_serving(&archive);
        let first = mock_window(&env, 0, &archive);
        let whole = mock_whole(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        std::fs::write(dir.path().join("unrelated.txt"), "not from the archive")
            .expect("could not write an unrelated file");

        download(&env, &dir, |_| {}).expect("the download should succeed");

        assert_eq!(first.calls(), 1);
        assert_eq!(whole.calls(), 1);
        assert_members_written(&dir);
    }

    #[test]
    fn a_directory_entry_that_is_on_disk_is_not_an_earlier_download() {
        // The archive starts with `./`, which is the download directory
        // itself, and so is always on disk.
        let mut builder = tar::Builder::new(Vec::new());
        let mut dir_header = tar::Header::new_gnu();
        dir_header.set_entry_type(tar::EntryType::Directory);
        dir_header.set_size(0);
        dir_header.set_mode(0o755);
        dir_header.set_cksum();
        builder
            .append_data(&mut dir_header, "./", std::io::empty())
            .expect("could not add the directory entry");
        for (name, size) in MEMBERS {
            let mut header = tar::Header::new_gnu();
            header.set_size(size as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, name, member_contents(size).as_slice())
                .expect("could not build the test tar");
        }
        let archive = builder.into_inner().expect("could not finish the test tar");
        let data = data_positions(&archive);

        let env = env_serving(&archive);
        mock_window(&env, 0, &archive);
        let rest = mock_rest(&env, data[1], &archive);
        let whole = mock_whole(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        std::fs::write(dir.path().join("unrelated.txt"), "not from the archive")
            .expect("could not write an unrelated file");

        download(&env, &dir, |_| {}).expect("the download should succeed");

        assert_eq!(
            rest.calls(),
            0,
            "nothing of the archive is on disk to resume from"
        );
        assert_eq!(whole.calls(), 1);
        assert_members_written(&dir);
    }

    #[test]
    fn a_server_that_ignores_range_requests_gets_a_whole_download() {
        let archive = test_archive();
        let env = env_serving(&archive);
        // Answers every request, with or without a range, with the whole archive.
        let any = env.server.mock(|when, then| {
            when.method(GET).path(DOWNLOAD_PATH);
            then.status(200).body(&archive);
        });
        let dir = TempDir::new().expect("could not create a download directory");
        write_members(&dir, &["a.dat"]);

        download(&env, &dir, |_| {}).expect("the download should succeed");

        assert_eq!(any.calls(), 2, "the check, then the whole download");
        assert_members_written(&dir);
    }

    #[test]
    fn without_a_hash_check_a_reused_file_is_still_checked() {
        let archive = test_archive();
        let data = data_positions(&archive);
        let env = env_serving(&archive);
        mock_window(&env, 0, &archive);
        let rest = mock_rest(&env, data[1], &archive);
        let whole = mock_whole(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        // The right size, the wrong contents.
        std::fs::write(dir.path().join("a.dat"), vec![b'x'; 1000]).expect("could not write a.dat");

        download(&env, &dir, |opts| {
            opts.hash = false;
            opts.retry_duration = ONE_RETRY;
        })
        .expect("the retry should fetch the whole archive and succeed");

        assert_eq!(rest.calls(), 1, "the first attempt used the file on disk");
        assert_eq!(
            whole.calls(),
            1,
            "the hash failed, so the retry fetched the whole archive"
        );
        assert_members_written(&dir);
    }

    #[test]
    fn without_a_hash_check_correct_files_on_disk_are_used() {
        let archive = test_archive();
        let data = data_positions(&archive);
        let env = env_serving(&archive);
        mock_window(&env, 0, &archive);
        let rest = mock_rest(&env, data[1], &archive);
        let whole = mock_whole(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        write_members(&dir, &["a.dat"]);

        download(&env, &dir, |opts| opts.hash = false).expect("the rerun should succeed");

        assert_eq!(rest.calls(), 1);
        assert_eq!(whole.calls(), 0);
        assert_members_written(&dir);
    }
}

// ---------------------------------------------------------------------------
// Tar entries whose path is not inside the download directory
// ---------------------------------------------------------------------------

mod unsafe_paths {
    use httpmock::prelude::*;
    use sha1::{Digest, Sha1};
    use tempfile::TempDir;

    use super::{options, ready_job_serving, sha1_hex, DOWNLOAD_PATH};
    use crate::mwa_asvo::download::{untar_stream_with_sidecar, ResumePoint, EARLIER_FILES_WINDOW};
    use crate::mwa_asvo::MwaAsvoClient;
    // Only the Unix tests (links) check an error.
    #[cfg(unix)]
    use crate::mwa_asvo::MwaAsvoError;
    use crate::test_common::*;
    use crate::test_config::client_config;

    const LOG_PREFIX: &str = "test:";

    /// A tar archive of `members`, with each name written into the header
    /// as it is. `tar::Builder` refuses unsafe names, so the header is set
    /// by hand.
    fn archive_with(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in members {
            let mut header = tar::Header::new_gnu();
            let gnu = header.as_gnu_mut().expect("a GNU header");
            gnu.name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_cksum();
            builder
                .append(&header, *data)
                .expect("could not build the test tar");
        }
        builder.into_inner().expect("could not finish the test tar")
    }

    /// Unpack `archive` into `unpack_dir` and check that the hash still
    /// covers the whole archive.
    fn unpack(archive: &[u8], unpack_dir: &std::path::Path) {
        let dir_path = unpack_dir.display().to_string();
        let mut checkpoint = None;
        let hasher = untar_stream_with_sidecar(
            archive,
            ResumePoint::from_start(),
            &crate::mwa_asvo::download::DownloadRoot::open(unpack_dir)
                .expect("could not open the download directory"),
            LOG_PREFIX,
            &options(&dir_path),
            &mut checkpoint,
            None,
        )
        .expect("the archive should be unpacked");
        assert_eq!(hasher.finalize()[..], Sha1::digest(archive)[..]);
    }

    /// Unpack `archive` into `unpack_dir`, and give the result of the unpack.
    #[cfg(unix)]
    fn try_unpack(archive: &[u8], unpack_dir: &std::path::Path) -> Result<(), MwaAsvoError> {
        let dir_path = unpack_dir.display().to_string();
        let mut checkpoint = None;
        untar_stream_with_sidecar(
            archive,
            ResumePoint::from_start(),
            &crate::mwa_asvo::download::DownloadRoot::open(unpack_dir)
                .expect("could not open the download directory"),
            LOG_PREFIX,
            &options(&dir_path),
            &mut checkpoint,
            None,
        )
        .map(|_| ())
    }

    #[test]
    fn an_entry_with_a_parent_dir_path_is_skipped() {
        let dir = TempDir::new().expect("could not create a directory");
        let unpack_dir = dir.path().join("download");
        std::fs::create_dir(&unpack_dir).expect("could not create the download directory");
        let archive = archive_with(&[("../escaped.dat", b"outside"), ("good.dat", b"inside")]);

        unpack(&archive, &unpack_dir);

        assert!(
            !dir.path().join("escaped.dat").exists(),
            "nothing may be written outside"
        );
        assert_eq!(
            std::fs::read(unpack_dir.join("good.dat")).expect("good.dat"),
            b"inside"
        );
    }

    #[test]
    fn an_entry_with_an_absolute_path_is_skipped() {
        let dir = TempDir::new().expect("could not create a download directory");
        let elsewhere = TempDir::new().expect("could not create a second directory");
        let absolute = elsewhere.path().join("escaped.dat").display().to_string();
        let archive = archive_with(&[(absolute.as_str(), b"outside"), ("good.dat", b"inside")]);

        unpack(&archive, dir.path());

        assert!(
            !elsewhere.path().join("escaped.dat").exists(),
            "nothing may be written outside"
        );
        assert_eq!(
            std::fs::read(dir.path().join("good.dat")).expect("good.dat"),
            b"inside"
        );
    }

    /// A file entry whose path names no file (empty, or only `.`) would be
    /// written to the download directory itself. It is skipped, and the
    /// entries after it are still unpacked.
    #[test]
    fn an_entry_with_no_name_is_skipped() {
        for name in ["", "."] {
            let dir = TempDir::new().expect("could not create a download directory");
            let archive = archive_with(&[(name, b"no name"), ("good.dat", b"inside")]);

            unpack(&archive, dir.path());

            let written: Vec<_> = std::fs::read_dir(dir.path())
                .expect("could not read the download directory")
                .map(|entry| entry.expect("a directory entry").file_name())
                .collect();
            assert_eq!(written, ["good.dat"], "entry name {name:?}");
            assert_eq!(
                std::fs::read(dir.path().join("good.dat")).expect("good.dat"),
                b"inside"
            );
        }
    }

    /// An entry whose file is already a symbolic link (here to a file
    /// outside the download directory) is an error: nothing is written
    /// through the link.
    #[cfg(unix)]
    #[test]
    fn an_entry_whose_file_is_a_symlink_is_an_error() {
        let dir = TempDir::new().expect("could not create a download directory");
        let elsewhere = TempDir::new().expect("could not create a second directory");
        let target = elsewhere.path().join("victim.dat");
        std::fs::write(&target, b"untouched").expect("could not write the target");
        let link = dir.path().join("link.dat");
        std::os::unix::fs::symlink(&target, &link).expect("could not make the link");
        let archive = archive_with(&[("link.dat", b"outside"), ("good.dat", b"inside")]);

        let err = try_unpack(&archive, dir.path()).expect_err("the link should be refused");

        assert!(
            matches!(&err, MwaAsvoError::SymlinkInDownloadDir { path } if *path == link),
            "{err:?}"
        );
        assert_eq!(std::fs::read(&target).expect("the target"), b"untouched");
    }

    /// An entry below a directory that is a symbolic link is an error:
    /// nothing is written through the link.
    #[cfg(unix)]
    #[test]
    fn an_entry_below_a_symlinked_directory_is_an_error() {
        let dir = TempDir::new().expect("could not create a download directory");
        let elsewhere = TempDir::new().expect("could not create a second directory");
        let link = dir.path().join("sub");
        std::os::unix::fs::symlink(elsewhere.path(), &link).expect("could not make the link");
        let archive = archive_with(&[("sub/escaped.dat", b"outside"), ("good.dat", b"inside")]);

        let err = try_unpack(&archive, dir.path()).expect_err("the link should be refused");

        assert!(
            matches!(&err, MwaAsvoError::SymlinkInDownloadDir { path } if *path == link),
            "{err:?}"
        );
        assert!(
            !elsewhere.path().join("escaped.dat").exists(),
            "nothing may be written through the link"
        );
    }

    /// A link that points nowhere is refused as well.
    #[cfg(unix)]
    #[test]
    fn an_entry_whose_file_is_a_dangling_symlink_is_an_error() {
        let dir = TempDir::new().expect("could not create a download directory");
        let elsewhere = TempDir::new().expect("could not create a second directory");
        let missing = elsewhere.path().join("missing.dat");
        std::os::unix::fs::symlink(&missing, dir.path().join("link.dat"))
            .expect("could not make the link");
        let archive = archive_with(&[("link.dat", b"outside")]);

        let err = try_unpack(&archive, dir.path()).expect_err("the link should be refused");

        assert!(
            matches!(err, MwaAsvoError::SymlinkInDownloadDir { .. }),
            "{err:?}"
        );
        assert!(!missing.exists(), "nothing may be written through the link");
    }

    /// A directory entry that is already a link is refused too.
    #[cfg(unix)]
    #[test]
    fn a_directory_entry_that_is_a_symlink_is_an_error() {
        let dir = TempDir::new().expect("could not create a download directory");
        let elsewhere = TempDir::new().expect("could not create a second directory");
        std::os::unix::fs::symlink(elsewhere.path(), dir.path().join("sub"))
            .expect("could not make the link");
        let archive = archive_with(&[("sub/", b""), ("sub/a.dat", b"outside")]);

        let err = try_unpack(&archive, dir.path()).expect_err("the link should be refused");

        assert!(
            matches!(err, MwaAsvoError::SymlinkInDownloadDir { .. }),
            "{err:?}"
        );
        assert!(!elsewhere.path().join("a.dat").exists());
    }

    /// The download directory itself may be a symbolic link: only what is
    /// below it is checked.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_download_directory_is_allowed() {
        let dir = TempDir::new().expect("could not create a directory");
        let real = dir.path().join("real");
        std::fs::create_dir(&real).expect("could not create the real directory");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).expect("could not make the link");
        let archive = archive_with(&[("sub/a.dat", b"inside")]);

        try_unpack(&archive, &link).expect("the archive should be unpacked");

        assert_eq!(
            std::fs::read(real.join("sub").join("a.dat")).expect("a.dat"),
            b"inside"
        );
    }

    /// `entry_target` names the link that is on the way.
    #[cfg(unix)]
    #[test]
    fn entry_target_names_the_link_on_the_way() {
        use crate::mwa_asvo::download::{entry_target, EntryTarget};

        let dir = TempDir::new().expect("could not create a download directory");
        let elsewhere = TempDir::new().expect("could not create a second directory");
        let link = dir.path().join("sub");
        std::os::unix::fs::symlink(elsewhere.path(), &link).expect("could not make the link");

        assert!(matches!(
            entry_target(dir.path(), std::path::Path::new("sub/deeper/a.dat")),
            EntryTarget::ThroughLink(path) if path == link
        ));
        assert!(matches!(
            entry_target(dir.path(), std::path::Path::new("other/a.dat")),
            EntryTarget::File(_)
        ));
    }

    #[test]
    fn a_rerun_carries_on_from_a_skipped_entry() {
        let a_data = vec![b'a'; 1000];
        let archive = archive_with(&[
            ("a.dat", &a_data),
            ("../escaped.dat", &[b'e'; 600]),
            ("c.dat", &[b'c'; 700]),
        ]);
        let escaped_data_pos = {
            let mut tar = tar::Archive::new(archive.as_slice());
            let mut entries = tar.entries().expect("the test tar should be readable");
            entries.next();
            entries
                .next()
                .expect("a second entry")
                .expect("a readable entry")
                .raw_file_position()
        };

        let env = TestEnv::with_session();
        env.mock_get_jobs(vec![ready_job_serving(
            &env.server.url(DOWNLOAD_PATH),
            archive.len() as u64,
            &sha1_hex(&archive),
        )]);
        let window_end = EARLIER_FILES_WINDOW.min(archive.len() as u64);
        let check = env.server.mock(|when, then| {
            when.method(GET)
                .path(DOWNLOAD_PATH)
                .header("range", format!("bytes=0-{}", window_end - 1).as_str());
            then.status(206).body(&archive[..window_end as usize]);
        });
        let rest = env.server.mock(|when, then| {
            when.method(GET)
                .path(DOWNLOAD_PATH)
                .header("range", format!("bytes={escaped_data_pos}-").as_str());
            then.status(206).body(&archive[escaped_data_pos as usize..]);
        });

        let dir = TempDir::new().expect("could not create a directory");
        let unpack_dir = dir.path().join("download");
        std::fs::create_dir(&unpack_dir).expect("could not create the download directory");
        std::fs::write(unpack_dir.join("a.dat"), &a_data).expect("could not write a.dat");
        let dir_path = unpack_dir.display().to_string();

        let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
        client
            .download_job(
                crate::test_config::TEST_MWA_ASVO_JOB_ID,
                &options(&dir_path),
            )
            .expect("the rerun should succeed and match the hash");

        assert_eq!(check.calls(), 1);
        assert_eq!(
            rest.calls(),
            1,
            "the download carries on from the skipped entry"
        );
        assert!(
            !dir.path().join("escaped.dat").exists(),
            "nothing may be written outside"
        );
        assert_eq!(
            std::fs::read(unpack_dir.join("c.dat")).expect("c.dat"),
            vec![b'c'; 700]
        );
    }
}

// ---------------------------------------------------------------------------
// The resume file (sidecar) of a stream-untar download
// ---------------------------------------------------------------------------

mod sidecar {
    use std::time::{Duration, SystemTime};

    use httpmock::prelude::*;
    use serde_json::Value;
    use tempfile::TempDir;

    use super::{options, ready_job_serving, sha1_hex, DOWNLOAD_FILE, DOWNLOAD_PATH};
    use crate::mwa_asvo::download::{EARLIER_FILES_WINDOW, SIDECAR_SUFFIX};
    use crate::mwa_asvo::{DownloadOptions, MwaAsvoClient, MwaAsvoError};
    use crate::test_common::*;
    use crate::test_config::client_config;

    const MEMBERS: [(&str, usize); 3] = [("a.dat", 1000), ("b.dat", 3000), ("c.dat", 700)];

    fn member_contents(size: usize) -> Vec<u8> {
        (0..size).map(|i| b'0' + (i % 10) as u8).collect()
    }

    fn test_archive() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, size) in MEMBERS {
            let mut header = tar::Header::new_gnu();
            header.set_size(size as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, name, member_contents(size).as_slice())
                .expect("could not build the test tar");
        }
        builder.into_inner().expect("could not finish the test tar")
    }

    fn c_data_pos(archive: &[u8]) -> u64 {
        let mut tar = tar::Archive::new(archive);
        tar.entries()
            .expect("the test tar should be readable")
            .nth(2)
            .expect("a third entry")
            .expect("a readable entry")
            .raw_file_position()
    }

    fn sidecar_file(dir: &TempDir) -> std::path::PathBuf {
        dir.path().join(format!(".{DOWNLOAD_FILE}{SIDECAR_SUFFIX}"))
    }

    fn assert_members_written(dir: &TempDir) {
        for (name, size) in MEMBERS {
            let written =
                std::fs::read(dir.path().join(name)).expect("the member should be on disk");
            assert_eq!(
                written,
                member_contents(size),
                "{name} has the wrong contents"
            );
        }
    }

    /// The mock server and the requests of the tests: the check's range
    /// request, the whole archive, and the rest of the archive from `c.dat`.
    struct Server<'a> {
        env: &'a TestEnv,
        check: httpmock::Mock<'a>,
        rest: httpmock::Mock<'a>,
    }

    fn serve<'a>(env: &'a TestEnv, archive: &[u8]) -> Server<'a> {
        env.mock_get_jobs(vec![ready_job_serving(
            &env.server.url(DOWNLOAD_PATH),
            archive.len() as u64,
            &sha1_hex(archive),
        )]);
        let window_end = EARLIER_FILES_WINDOW.min(archive.len() as u64);
        let check = env.server.mock(|when, then| {
            when.method(GET)
                .path(DOWNLOAD_PATH)
                .header("range", format!("bytes=0-{}", window_end - 1).as_str());
            then.status(206).body(&archive[..window_end as usize]);
        });
        env.server.mock(|when, then| {
            when.method(GET).path(DOWNLOAD_PATH).header_missing("range");
            then.status(200).body(archive);
        });
        let start = c_data_pos(archive);
        let rest = env.server.mock(|when, then| {
            when.method(GET)
                .path(DOWNLOAD_PATH)
                .header("range", format!("bytes={start}-").as_str());
            then.status(206).body(&archive[start as usize..]);
        });
        Server { env, check, rest }
    }

    fn download(
        server: &Server,
        dir: &TempDir,
        configure: impl FnOnce(&mut DownloadOptions),
    ) -> Result<(), MwaAsvoError> {
        let dir_path = dir.path().display().to_string();
        let mut opts = options(&dir_path);
        configure(&mut opts);
        let client =
            MwaAsvoClient::new(client_config(server.env)).expect("client should be created");
        client
            .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
            .map(|_| ())
    }

    /// A first run that writes `a.dat` and `b.dat` and then fails: a
    /// directory is in the place of `c.dat`. The directory is then removed,
    /// as a user would fix the problem.
    fn failed_first_run(server: &Server, dir: &TempDir) {
        std::fs::create_dir(dir.path().join("c.dat")).expect("could not create the obstacle");
        let err = download(server, dir, |_| {}).expect_err("writing c.dat should fail");
        assert!(
            matches!(err, MwaAsvoError::CannotCreate { .. }),
            "got {err:?}"
        );
        std::fs::remove_dir(dir.path().join("c.dat")).expect("could not remove the obstacle");
        assert!(
            sidecar_file(dir).exists(),
            "the failed run should leave a resume file"
        );
    }

    /// Change one field of the resume file.
    fn edit_sidecar(dir: &TempDir, edit: impl FnOnce(&mut Value)) {
        let path = sidecar_file(dir);
        let mut sidecar: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("the resume file"))
                .expect("the resume file should be JSON");
        edit(&mut sidecar);
        std::fs::write(&path, serde_json::to_vec(&sidecar).expect("JSON"))
            .expect("could not write the resume file");
    }

    #[test]
    fn a_rerun_uses_the_resume_file_of_a_failed_run() {
        let archive = test_archive();
        let env = TestEnv::with_session();
        let server = serve(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        failed_first_run(&server, &dir);
        let checks_before = server.check.calls();

        download(&server, &dir, |_| {}).expect("the rerun should succeed and match the hash");

        assert_eq!(
            server.check.calls(),
            checks_before,
            "the resume file replaces the check"
        );
        assert_eq!(server.rest.calls(), 1, "only c.dat should be fetched");
        assert_members_written(&dir);
        assert!(
            !sidecar_file(&dir).exists(),
            "a finished download deletes its resume file"
        );
    }

    #[test]
    fn a_rerun_without_a_hash_check_still_checks_the_hash_from_the_resume_file() {
        let archive = test_archive();
        let env = TestEnv::with_session();
        let server = serve(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        failed_first_run(&server, &dir);
        // The saved hash state is wrong, so only the hash check can notice.
        edit_sidecar(&dir, |sidecar| {
            let state = sidecar["hasher_state"]
                .as_str()
                .expect("a state")
                .to_string();
            let mut bytes =
                base64::Engine::decode(&base64::engine::general_purpose::STANDARD, state)
                    .expect("base64");
            bytes[0] ^= 0xff;
            sidecar["hasher_state"] =
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes).into();
        });

        let err = download(&server, &dir, |opts| opts.hash = false)
            .expect_err("the forced hash check should fail");

        assert!(
            matches!(err, MwaAsvoError::HashMismatch { .. }),
            "got {err:?}"
        );
        assert!(
            !sidecar_file(&dir).exists(),
            "a failed hash deletes the resume file"
        );
    }

    #[test]
    fn a_resume_file_is_not_used_when_a_file_changed_after_it() {
        let archive = test_archive();
        let env = TestEnv::with_session();
        let server = serve(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        failed_first_run(&server, &dir);
        let checks_before = server.check.calls();
        // Same contents, a new modification time.
        let a = std::fs::File::options()
            .write(true)
            .open(dir.path().join("a.dat"))
            .expect("a.dat");
        a.set_modified(SystemTime::now() + Duration::from_secs(60))
            .expect("could not set the modification time");
        drop(a);

        download(&server, &dir, |_| {}).expect("the rerun should succeed");

        assert_eq!(
            server.check.calls(),
            checks_before + 1,
            "the files on disk are checked instead"
        );
        assert_eq!(server.rest.calls(), 1);
        assert_members_written(&dir);
    }

    /// A file whose contents were changed, and whose modification time was
    /// then set back, does not pass as finished: its status change time
    /// changed. The changed bytes are then read, and the hash check fails.
    #[cfg(unix)]
    #[test]
    fn a_resume_file_is_not_used_when_a_file_changed_and_its_time_was_set_back() {
        let archive = test_archive();
        let env = TestEnv::with_session();
        let server = serve(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        failed_first_run(&server, &dir);
        let path = dir.path().join("a.dat");
        let modified = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .expect("the modification time of a.dat");
        let size = std::fs::metadata(&path).expect("a.dat").len() as usize;
        std::fs::write(&path, vec![b'x'; size]).expect("could not change a.dat");
        let a = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("a.dat");
        a.set_modified(modified)
            .expect("could not set the modification time back");
        drop(a);

        let err = download(&server, &dir, |_| {})
            .expect_err("the changed file should fail the hash check");

        assert!(
            matches!(err, MwaAsvoError::HashMismatch { .. }),
            "got {err:?}"
        );
    }

    /// A resume file that cannot be written (a link, or a directory, at its
    /// temporary path) does not stop the download, and nothing is written
    /// through the link.
    #[cfg(unix)]
    #[test]
    fn a_resume_file_that_cannot_be_written_does_not_stop_the_download() {
        let archive = test_archive();
        for obstacle_is_a_link in [true, false] {
            let env = TestEnv::with_session();
            let server = serve(&env, &archive);
            let dir = TempDir::new().expect("could not create a download directory");
            let elsewhere = TempDir::new().expect("could not create a second directory");
            let mut tmp = sidecar_file(&dir).into_os_string();
            tmp.push(".tmp");
            if obstacle_is_a_link {
                std::os::unix::fs::symlink(elsewhere.path().join("victim"), &tmp)
                    .expect("could not make the link");
            } else {
                std::fs::create_dir(&tmp).expect("could not create the obstacle");
            }
            std::fs::create_dir(dir.path().join("c.dat")).expect("could not create the obstacle");

            let err = download(&server, &dir, |_| {}).expect_err("writing c.dat should fail");

            assert!(
                matches!(err, MwaAsvoError::CannotCreate { .. }),
                "got {err:?}"
            );
            assert!(
                !sidecar_file(&dir).exists(),
                "no resume file can be written"
            );
            assert!(
                !elsewhere.path().join("victim").exists(),
                "nothing may be written through the link"
            );
        }
    }

    #[test]
    fn a_resume_file_for_another_archive_is_not_used() {
        let archive = test_archive();
        let env = TestEnv::with_session();
        let server = serve(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        failed_first_run(&server, &dir);
        let checks_before = server.check.calls();
        edit_sidecar(&dir, |sidecar| {
            sidecar["archive_sha1"] = sha1_hex(b"another archive").into()
        });

        download(&server, &dir, |_| {}).expect("the rerun should succeed");

        assert_eq!(
            server.check.calls(),
            checks_before + 1,
            "the files on disk are checked instead"
        );
        assert_members_written(&dir);
    }

    #[test]
    fn a_resume_file_with_an_unsafe_path_is_not_used() {
        let archive = test_archive();
        let env = TestEnv::with_session();
        let server = serve(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        failed_first_run(&server, &dir);
        let checks_before = server.check.calls();
        edit_sidecar(&dir, |sidecar| {
            sidecar["files"][0]["path"] = "../a.dat".into()
        });

        download(&server, &dir, |_| {}).expect("the rerun should succeed");

        assert_eq!(
            server.check.calls(),
            checks_before + 1,
            "the files on disk are checked instead"
        );
        assert_members_written(&dir);
    }

    #[test]
    fn no_resume_ignores_the_resume_file_and_deletes_it_when_finished() {
        let archive = test_archive();
        let env = TestEnv::with_session();
        let server = serve(&env, &archive);
        let dir = TempDir::new().expect("could not create a download directory");
        failed_first_run(&server, &dir);

        download(&server, &dir, |opts| opts.no_resume = true).expect("the download should succeed");

        assert_eq!(server.rest.calls(), 0, "the whole archive is fetched");
        assert_members_written(&dir);
        assert!(!sidecar_file(&dir).exists());
    }
}

// ---------------------------------------------------------------------------
// Files that cannot be downloaded
// ---------------------------------------------------------------------------

/// A completed job with one file, `file`, in its `product`.
fn ready_job_with_file(file: Value) -> Value {
    let mut detail = job_detail(TEST_JOB_ID as i64, TEST_OBS_ID, "completed", 1);
    detail["product"] = json!({ "files": [file] });
    detail
}

/// Download the test job into a new directory, which must stay empty.
fn download_fails(env: &TestEnv) -> MwaAsvoError {
    let dir = TempDir::new().expect("could not create a download directory");
    let client = MwaAsvoClient::new(client_config(env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect_err("expected the download to fail");
    assert_eq!(
        std::fs::read_dir(dir.path())
            .expect("the download directory should exist")
            .count(),
        0,
        "nothing should have been written"
    );
    err
}

/// The files of a DUG job are not reachable from here, so the download
/// fails rather than reporting a success.
#[test]
fn a_dug_job_is_reported_as_not_reachable() {
    use crate::mwa_asvo::api::openapi::DeliveryDestination;

    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![ready_job_with_file(
        json!({ "type": "dug", "path": "/dug/asvo/12345", "size": 5 }),
    )]);

    match download_fails(&env) {
        MwaAsvoError::FilesNotReachable {
            job_id,
            delivery,
            path,
        } => {
            assert_eq!(job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID);
            assert_eq!(delivery, DeliveryDestination::Dug);
            assert_eq!(path.as_deref(), Some("/dug/asvo/12345"));
        }
        other => panic!("expected FilesNotReachable, got {other:?}"),
    }
}

/// A Scratch job whose path this host cannot reach fails the download.
#[test]
fn a_scratch_job_that_this_host_cannot_reach_is_reported() {
    use crate::mwa_asvo::api::openapi::DeliveryDestination;

    let unreachable = TempDir::new().expect("could not create a directory");
    let path = unreachable.path().join("not-here").display().to_string();
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![ready_job_with_file(
        json!({ "type": "scratch", "path": path, "size": 5 }),
    )]);

    match download_fails(&env) {
        MwaAsvoError::FilesNotReachable {
            delivery,
            path: reported,
            ..
        } => {
            assert_eq!(delivery, DeliveryDestination::Scratch);
            assert_eq!(reported.as_deref(), Some(path.as_str()));
        }
        other => panic!("expected FilesNotReachable, got {other:?}"),
    }
}

/// An Acacia file without a SHA-1 hash is refused before any request, with
/// an error rather than a panic.
#[test]
fn a_file_without_a_hash_is_refused_before_any_request() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body("not fetched");
    });
    env.mock_get_jobs(vec![ready_job_with_file(json!({
        "type": "acacia",
        "url": env.server.url(DOWNLOAD_PATH),
        "size": 11
    }))]);

    match download_fails(&env) {
        MwaAsvoError::NoHash { job_id } => {
            assert_eq!(job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID)
        }
        other => panic!("expected NoHash, got {other:?}"),
    }
    assert_eq!(file.calls(), 0);
}

/// A download URL whose path names no file is reported, with an error
/// rather than a panic, and nothing is fetched.
#[test]
fn a_download_url_with_no_file_name_is_reported() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path("/downloads/");
        then.status(200).body("not fetched");
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url("/downloads/"),
        11,
        &"0".repeat(40),
    )]);

    match download_fails(&env) {
        MwaAsvoError::NoUrl { job_id } => {
            assert_eq!(job_id, crate::test_config::TEST_MWA_ASVO_JOB_ID)
        }
        other => panic!("expected NoUrl, got {other:?}"),
    }
    assert_eq!(file.calls(), 0);
}

/// A hash mismatch names the file by its name in the download directory,
/// not by its download URL, which is a signed URL.
#[test]
fn a_hash_mismatch_names_the_file_not_the_url() {
    let env = TestEnv::with_session();
    let payload = "giant-squid hash mismatch payload";
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    let url = format!("{}?Signature=secret", env.server.url(DOWNLOAD_PATH));
    env.mock_get_jobs(vec![ready_job_serving(
        &url,
        payload.len() as u64,
        &"0".repeat(40),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the hash check should fail");

    match err {
        MwaAsvoError::HashMismatch { file, .. } => {
            assert_eq!(file, dir.path().join(DOWNLOAD_FILE).display().to_string());
            assert!(!file.contains("Signature"), "{file}");
        }
        other => panic!("expected HashMismatch, got {other:?}"),
    }
}

/// A Scratch job that this host can reach is moved into the download
/// directory, as an Acacia job is downloaded into it.
#[test]
fn a_scratch_folder_that_is_not_named_for_the_job_id_is_not_moved() {
    let scratch = TempDir::new().expect("could not create a scratch directory");
    let other = scratch.path().join(".ssh");
    std::fs::create_dir(&other).expect("could not create the folder");
    std::fs::write(other.join("id_ed25519"), "key").expect("could not write a file");
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![ready_job_with_file(json!({
        "type": "scratch",
        "path": other.display().to_string(),
        "size": 3
    }))]);

    let err = download_fails(&env);

    assert!(matches!(err, MwaAsvoError::InvalidJob { .. }), "{err:?}");
    assert!(
        other.join("id_ed25519").exists(),
        "the folder should stay where it is"
    );
}

#[test]
fn a_reachable_scratch_job_is_moved_into_the_download_directory() {
    let scratch = TempDir::new().expect("could not create a scratch directory");
    let job_dir = scratch.path().join("12345");
    std::fs::create_dir(&job_dir).expect("could not create the job directory");
    std::fs::write(job_dir.join("a.fits"), "data").expect("could not write a file");
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![ready_job_with_file(json!({
        "type": "scratch",
        "path": job_dir.display().to_string(),
        "size": 4
    }))]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect("the move should succeed");

    assert!(!job_dir.exists(), "the job's files should have moved");
    let moved = std::fs::read_to_string(dir.path().join("12345").join("a.fits"))
        .expect("the files should be in the download directory");
    assert_eq!(moved, "data");
}

/// The copy of a cross-file-system move copies a whole directory (files,
/// subdirectories and symbolic links, as links), then removes the source.
#[test]
fn a_move_by_copy_copies_everything_and_removes_the_source() {
    use crate::mwa_asvo::download::copy_then_remove;

    let scratch = TempDir::new().expect("could not create a directory");
    let from = scratch.path().join("12345");
    std::fs::create_dir_all(from.join("sub")).expect("could not create directories");
    std::fs::write(from.join("a.fits"), "a").expect("could not write a file");
    std::fs::write(from.join("sub").join("b.fits"), "b").expect("could not write a file");
    #[cfg(unix)]
    std::os::unix::fs::symlink("a.fits", from.join("link")).expect("could not make a link");
    let dir = TempDir::new().expect("could not create a download directory");
    let to = dir.path().join("12345");

    copy_then_remove(&from, &to).expect("the copy should succeed");

    assert!(!from.exists(), "the source should be removed");
    assert_eq!(std::fs::read_to_string(to.join("a.fits")).unwrap(), "a");
    assert_eq!(
        std::fs::read_to_string(to.join("sub").join("b.fits")).unwrap(),
        "b"
    );
    #[cfg(unix)]
    assert_eq!(
        std::fs::read_link(to.join("link")).unwrap(),
        std::path::Path::new("a.fits")
    );
}

/// A copy that stops halfway leaves nothing at the target, so a rerun can
/// move the files. Before, the partial copy was at the target, and every
/// rerun failed with `DestinationExists`.
#[cfg(unix)]
#[test]
fn a_move_by_copy_that_stops_halfway_does_not_block_a_rerun() {
    use std::os::unix::fs::PermissionsExt;

    use crate::mwa_asvo::download::{copy_then_remove, move_target, MoveTarget};

    /// No permissions: the copy cannot read the file, and fails there.
    const NO_ACCESS: u32 = 0o000;
    /// The mode of the file after the test gives the access back.
    const READ_WRITE: u32 = 0o644;

    let scratch = TempDir::new().expect("could not create a directory");
    let from = scratch.path().join("12345");
    std::fs::create_dir_all(&from).expect("could not create the job folder");
    std::fs::write(from.join("a.fits"), "a").expect("could not write a file");
    let unreadable = from.join("b.fits");
    std::fs::write(&unreadable, "b").expect("could not write a file");
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(NO_ACCESS))
        .expect("could not remove the access");
    let dir = TempDir::new().expect("could not create a download directory");
    let to = dir.path().join("12345");
    let job_id = crate::test_config::job_id(12345);

    copy_then_remove(&from, &to).expect_err("the copy should fail at the unreadable file");

    assert_eq!(move_target(&from, &to, job_id).unwrap(), MoveTarget::Free);
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(READ_WRITE))
        .expect("could not give the access back");
    copy_then_remove(&from, &to).expect("the rerun should copy the files");
    assert_eq!(std::fs::read_to_string(to.join("b.fits")).unwrap(), "b");
    assert!(!from.exists(), "the source should be removed");
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["12345"], "no partial copy should be left");
}

/// A job list that the caller already has is used as it is: no job list
/// request is made.
#[test]
fn a_download_from_a_job_list_makes_no_job_list_request() {
    let env = TestEnv::with_session();
    let payload = "giant-squid job list payload";
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    let listing = env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        payload.len() as u64,
        &sha1_hex(payload.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let jobs = client
        .get_jobs(&crate::mwa_asvo::JobsFilter::default())
        .expect("the job list");
    client
        .download_job_from(&jobs, crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download by Job ID should succeed");
    let obs_id = crate::test_config::test_obs_id();
    std::fs::remove_file(dir.path().join(DOWNLOAD_FILE)).expect("the file was written");
    client
        .download_obs_from(&jobs, obs_id, &opts)
        .expect("the download by Obs ID should succeed");

    assert_eq!(listing.calls(), 1, "only the one get_jobs call");
}

/// The access token goes only to the MWA ASVO: a file of a job is fetched
/// from its own host (Acacia, here a second mock server) without it.
#[test]
fn the_access_token_is_not_sent_to_the_host_of_a_file() {
    let env = TestEnv::with_session();
    let acacia = MockServer::start();
    let payload = "giant-squid payload from another host";
    let file = acacia.mock(|when, then| {
        when.method(GET)
            .path(DOWNLOAD_PATH)
            .cookie_missing("mwa_access_token");
        then.status(200).body(payload);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &acacia.url(DOWNLOAD_PATH),
        payload.len() as u64,
        &sha1_hex(payload.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let result = client.download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts);

    assert_eq!(
        file.calls(),
        1,
        "the file request had the access token: {result:?}"
    );
    assert!(result.is_ok(), "{result:?}");
}

/// Download the tar `archive` of the test job with stream-untar into a new
/// directory, and return the directory and the result.
fn untar_download(archive: Vec<u8>) -> (TempDir, Result<crate::MwaAsvoJob, MwaAsvoError>) {
    let env = TestEnv::with_session();
    let sha1 = sha1_hex(&archive);
    let size = archive.len() as u64;
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(archive);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        size,
        &sha1,
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let result = client.download_job(
        crate::test_config::TEST_MWA_ASVO_JOB_ID,
        &options(&dir_path),
    );
    (dir, result)
}

/// A tar member in a subdirectory is unpacked when the archive has no
/// entry for the directory, as `tar -x` does: the directories are created.
#[test]
fn a_member_in_a_subdirectory_without_a_directory_entry_is_unpacked() {
    let archive = tar_containing("1065880128/sub/a.fits", "abc").into_bytes();

    let (dir, result) = untar_download(archive);

    assert!(result.is_ok(), "{result:?}");
    let written = std::fs::read_to_string(dir.path().join("1065880128/sub/a.fits"))
        .expect("the member should be unpacked");
    assert_eq!(written, "abc");
}

/// A directory entry whose path does not end in `/` is still a directory.
#[test]
fn a_directory_entry_without_a_slash_is_a_directory() {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Directory);
    header.set_size(0);
    header.set_mode(0o755);
    header.set_path("1065880128").expect("a valid path");
    header.set_cksum();
    builder
        .append(&header, std::io::empty())
        .expect("could not add the directory");
    let archive = builder.into_inner().expect("could not finish the test tar");

    let (dir, result) = untar_download(archive);

    assert!(result.is_ok(), "{result:?}");
    assert!(dir.path().join("1065880128").is_dir());
}

/// A symbolic link and a hard link in an archive are not unpacked (not as
/// links, and not as empty files), and the rest of the archive is.
#[test]
fn a_link_in_an_archive_is_not_unpacked() {
    let mut builder = tar::Builder::new(Vec::new());
    for (kind, name) in [
        (tar::EntryType::Symlink, "symlink.fits"),
        (tar::EntryType::Link, "hardlink.fits"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_size(0);
        header.set_mode(0o644);
        builder
            .append_link(&mut header, name, "/etc/passwd")
            .expect("could not add the link");
    }
    let mut header = tar::Header::new_gnu();
    header.set_size(3);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "a.fits", &b"abc"[..])
        .expect("could not add the file");
    let archive = builder.into_inner().expect("could not finish the test tar");

    let (dir, result) = untar_download(archive);

    assert!(result.is_ok(), "{result:?}");
    for name in ["symlink.fits", "hardlink.fits"] {
        assert!(
            std::fs::symlink_metadata(dir.path().join(name)).is_err(),
            "{name} should not be unpacked"
        );
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.fits")).expect("the file"),
        "abc"
    );
}

/// The completion log gives the bytes of the last attempt when they are not
/// the size of the file, and the throughput of that attempt.
#[test]
fn the_completion_text_gives_the_fetched_bytes_and_their_throughput() {
    use crate::mwa_asvo::download::completion_text;
    use std::time::Duration;

    let mib = crate::BYTES_PER_MIB as u64;

    assert_eq!(
        completion_text(
            10 * mib,
            10 * mib,
            Duration::from_secs(10),
            Duration::from_secs(10)
        ),
        "Completed download of 10.0 MiB in 10.000 s (1.0 MiB/s)"
    );
    assert_eq!(
        completion_text(
            10 * mib,
            2 * mib,
            Duration::from_secs(30),
            Duration::from_secs(2)
        ),
        "Completed download of 10.0 MiB in 30.000 s. The last attempt fetched 2.0 MiB (1.0 MiB/s)."
    );
    assert_eq!(
        completion_text(mib, mib, Duration::ZERO, Duration::ZERO),
        "Completed download of 1.0 MiB in 0.000 s (N/A)"
    );
    assert_eq!(
        completion_text(mib, mib, Duration::from_secs(61), Duration::from_secs(61)),
        "Completed download of 1.0 MiB in 1 min 1.00 s (16.8 KiB/s)"
    );
}

/// A Scratch job's files are not moved onto something that is already in
/// the download directory, and nothing is changed.
#[test]
fn a_scratch_move_does_not_replace_what_is_already_there() {
    let scratch = TempDir::new().expect("could not create a scratch directory");
    let job_dir = scratch.path().join("12345");
    std::fs::create_dir(&job_dir).expect("could not create the job directory");
    std::fs::write(job_dir.join("a.fits"), "new").expect("could not write a file");
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![ready_job_with_file(json!({
        "type": "scratch",
        "path": job_dir.display().to_string(),
        "size": 3
    }))]);
    let dir = TempDir::new().expect("could not create a download directory");
    std::fs::create_dir(dir.path().join("12345")).expect("could not create the target");
    std::fs::write(dir.path().join("12345").join("a.fits"), "old").expect("a file");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect_err("the move should be refused");

    assert!(
        matches!(err, MwaAsvoError::DestinationExists { .. }),
        "expected DestinationExists, got {err:?}"
    );
    assert_eq!(
        std::fs::read_to_string(job_dir.join("a.fits")).unwrap(),
        "new"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("12345").join("a.fits")).unwrap(),
        "old"
    );
}

/// The target of a Scratch move is checked first: free, the files
/// themselves, a symbolic link, or something else.
#[test]
fn the_target_of_a_scratch_move_is_checked_first() {
    use crate::mwa_asvo::download::{move_target, MoveTarget};

    let dir = TempDir::new().expect("could not create a directory");
    let from = dir.path().join("12345");
    std::fs::create_dir(&from).expect("could not create the job directory");
    let job_id = crate::test_config::TEST_MWA_ASVO_JOB_ID;

    let free = dir.path().join("free");
    assert_eq!(move_target(&from, &free, job_id).unwrap(), MoveTarget::Free);
    assert_eq!(
        move_target(&from, &from, job_id).unwrap(),
        MoveTarget::AlreadyThere
    );
    let other = dir.path().join("other");
    std::fs::write(&other, "x").expect("could not write a file");
    assert!(matches!(
        move_target(&from, &other, job_id),
        Err(MwaAsvoError::DestinationExists { .. })
    ));
    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("nowhere", &link).expect("could not make a link");
        assert!(matches!(
            move_target(&from, &link, job_id),
            Err(MwaAsvoError::SymlinkInDownloadDir { .. })
        ));
    }
}

/// The links of a Scratch job folder that point outside it are found: a
/// relative or an absolute target, at any depth, also when the target is
/// not there. Links that stay inside are not.
#[cfg(unix)]
#[test]
fn links_pointing_outside_a_job_folder_are_found() {
    use crate::mwa_asvo::download::links_pointing_outside;
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().expect("could not create a directory");
    let root = dir.path().join("12345");
    let deeper = root.join("sub");
    std::fs::create_dir_all(&deeper).expect("could not create the job folder");
    std::fs::write(root.join("a.fits"), "a").expect("could not write a file");
    let elsewhere = dir.path().join("elsewhere.fits");
    std::fs::write(&elsewhere, "e").expect("could not write a file");

    symlink("a.fits", root.join("inside_relative")).expect("link");
    symlink("../a.fits", deeper.join("inside_up")).expect("link");
    symlink(root.join("a.fits"), root.join("inside_absolute")).expect("link");
    symlink("../elsewhere.fits", root.join("outside_relative")).expect("link");
    symlink("../../elsewhere.fits", deeper.join("outside_deeper")).expect("link");
    symlink(&elsewhere, root.join("outside_absolute")).expect("link");
    symlink("../missing.fits", root.join("outside_dangling")).expect("link");

    let mut names: Vec<String> = links_pointing_outside(&root)
        .into_iter()
        .map(|(link, _)| {
            link.file_name()
                .expect("a link has a name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();

    assert_eq!(
        names,
        [
            "outside_absolute",
            "outside_dangling",
            "outside_deeper",
            "outside_relative"
        ]
    );
}

/// A folder with no links, and a folder that is not there, give no links.
#[test]
fn a_job_folder_without_links_has_none_pointing_outside() {
    use crate::mwa_asvo::download::links_pointing_outside;

    let dir = TempDir::new().expect("could not create a directory");
    std::fs::write(dir.path().join("a.fits"), "a").expect("could not write a file");

    assert!(links_pointing_outside(dir.path()).is_empty());
    assert!(links_pointing_outside(&dir.path().join("missing")).is_empty());
}

/// `create_file` refuses a symbolic link at the path itself, with the link
/// in the error, and writes nothing where the link points. This is the
/// guarantee that holds when a link is put in the place after a check.
#[cfg(unix)]
#[test]
fn create_file_refuses_a_symlink_and_changes_nothing() {
    use crate::mwa_asvo::download::create_file;

    let dir = TempDir::new().expect("could not create a directory");
    let elsewhere = TempDir::new().expect("could not create a second directory");
    let existing = elsewhere.path().join("victim.dat");
    std::fs::write(&existing, b"untouched").expect("could not write the target");
    let missing = elsewhere.path().join("missing.dat");
    let to_existing = dir.path().join("to_existing");
    let to_missing = dir.path().join("to_missing");
    std::os::unix::fs::symlink(&existing, &to_existing).expect("could not make a link");
    std::os::unix::fs::symlink(&missing, &to_missing).expect("could not make a link");

    for link in [&to_existing, &to_missing] {
        let err = create_file(&root_of(&dir), link).expect_err("the link should be refused");
        assert!(
            matches!(&err, MwaAsvoError::SymlinkInDownloadDir { path } if path == link),
            "{err:?}"
        );
    }
    assert_eq!(std::fs::read(&existing).expect("the target"), b"untouched");
    assert!(!missing.exists());
}

/// A keep-tar file that cannot be opened for another reason than a link (here
/// a directory is at its path) is `CannotCreate`, with the path.
#[test]
fn create_file_reports_a_directory_at_the_path() {
    use crate::mwa_asvo::download::create_file;

    let dir = TempDir::new().expect("could not create a directory");
    let path = dir.path().join("archive.tar");
    std::fs::create_dir(&path).expect("could not create the obstacle");

    let err = create_file(&root_of(&dir), &path).expect_err("a directory is not a file");

    assert!(
        matches!(&err, MwaAsvoError::CannotCreate { path: p, .. } if *p == path),
        "{err:?}"
    );
}

/// `create_file` makes a new file, and a failure that is not a link is
/// `CannotCreate`.
#[test]
fn create_file_makes_a_file_and_reports_other_failures() {
    use crate::mwa_asvo::download::create_file;

    let dir = TempDir::new().expect("could not create a directory");
    let path = dir.path().join("new.dat");
    drop(create_file(&root_of(&dir), &path).expect("the file"));
    assert!(path.is_file());

    let err = create_file(
        &root_of(&dir),
        &dir.path().join("no_such_dir").join("a.dat"),
    )
    .expect_err("the directory is missing");
    assert!(matches!(err, MwaAsvoError::CannotCreate { .. }), "{err:?}");
}

/// A second download of a Scratch job whose files an earlier download moved
/// into the download directory is not an error: nothing is at the Scratch path
/// any more, and the folder of the job is in the download directory.
#[test]
fn a_second_download_of_a_moved_scratch_job_succeeds() {
    let scratch = TempDir::new().expect("could not create a scratch directory");
    let job_dir = scratch.path().join("12345");
    std::fs::create_dir(&job_dir).expect("could not create the job directory");
    std::fs::write(job_dir.join("a.fits"), "data").expect("could not write a file");
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![ready_job_with_file(json!({
        "type": "scratch",
        "path": job_dir.display().to_string(),
        "size": 4
    }))]);
    let dir = TempDir::new().expect("could not create a download directory");
    let opts_dir = dir.path().display().to_string();

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&opts_dir),
        )
        .expect("the first download should move the files");
    assert!(!job_dir.exists());

    client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&opts_dir),
        )
        .expect("the second download should find the files already moved");

    assert_eq!(
        std::fs::read_to_string(dir.path().join("12345").join("a.fits")).unwrap(),
        "data"
    );
}

/// With nothing at the Scratch path, the target is checked: a directory is
/// the result of an earlier download, a file is in the way, and nothing there
/// is a job whose files cannot be reached.
#[test]
fn the_target_of_a_scratch_move_with_no_source_is_checked() {
    use crate::mwa_asvo::download::{move_target, MoveTarget};

    let dir = TempDir::new().expect("could not create a directory");
    let from = dir.path().join("scratch").join("12345");
    let job_id = crate::test_config::TEST_MWA_ASVO_JOB_ID;

    let moved = dir.path().join("moved");
    std::fs::create_dir(&moved).expect("could not create a directory");
    assert_eq!(
        move_target(&from, &moved, job_id).unwrap(),
        MoveTarget::AlreadyMoved
    );

    let file = dir.path().join("file");
    std::fs::write(&file, "x").expect("could not write a file");
    assert!(matches!(
        move_target(&from, &file, job_id),
        Err(MwaAsvoError::DestinationExists { .. })
    ));

    assert_eq!(
        move_target(&from, &dir.path().join("missing"), job_id).unwrap(),
        MoveTarget::Free
    );
}

// ---------------------------------------------------------------------------
// The URL of a file is signed: it must not reach an error message
// ---------------------------------------------------------------------------

/// A signature that no error message may contain.
const SIGNATURE: &str = "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5bC7dE9f";

/// A request that cannot connect shows the URL that failed, unless the
/// library removes it. The URL of a file is signed, so it must not.
#[test]
fn a_connection_error_does_not_show_the_signed_url() {
    let env = TestEnv::with_session();
    // A port that nothing listens on: bind one, then close it.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("could not bind a port")
        .local_addr()
        .expect("the listener has an address")
        .port();
    env.mock_get_jobs(vec![ready_job_serving(
        &format!("http://127.0.0.1:{port}{DOWNLOAD_PATH}?Signature={SIGNATURE}"),
        10,
        "0000000000000000000000000000000000000000",
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("a refused connection should fail the download");

    let message = format!("{err} {err:?}");
    assert!(!message.contains(SIGNATURE), "message: {message}");
}

/// The body of a failed file request is shown in the error. When it repeats
/// the signed URL, the URL is redacted.
#[test]
fn an_error_body_that_repeats_the_signed_url_is_redacted() {
    let env = TestEnv::with_session();
    let signed = format!("{}?Signature={SIGNATURE}", env.server.url(DOWNLOAD_PATH));
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(403).body(format!("Denied for {signed} today"));
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &signed,
        10,
        "0000000000000000000000000000000000000000",
    )]);

    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let mut opts = options(&dir_path);
    opts.keep_tar = true;

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("a 403 should fail the download");

    let message = format!("{err} {err:?}");
    assert!(!message.contains(SIGNATURE), "message: {message}");
    assert!(message.contains("Denied for"), "message: {message}");
}

// ---------------------------------------------------------------------------
// A directory for each job (`job_subdirectory`)
// ---------------------------------------------------------------------------

/// The name of the directory that a job of `TEST_JOB_ID` is downloaded into.
fn job_directory_name() -> String {
    TEST_JOB_ID.to_string()
}

/// A completed job `job_id` of the test observation, with one Acacia file.
fn ready_job_with_id(job_id: i64, url: &str, size: u64, sha1: &str) -> Value {
    let mut detail = ready_job_serving(url, size, sha1);
    detail["job_id"] = json!(job_id);
    detail
}

#[test]
fn with_a_job_subdirectory_the_tar_is_unpacked_into_a_directory_named_for_the_job() {
    let env = TestEnv::with_session();
    let contents = "METAFITS CONTENTS";
    let tar = tar_containing("1065880128.metafits", contents);
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(&tar);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        tar.len() as u64,
        &sha1_hex(tar.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        job_subdirectory: true,
        ..options(&dir_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    let job_dir = dir.path().join(job_directory_name());
    let unpacked = std::fs::read_to_string(job_dir.join("1065880128.metafits"))
        .expect("the archive contents should be in the directory of the job");
    assert_eq!(unpacked, contents);
    assert!(
        !dir.path().join("1065880128.metafits").exists(),
        "nothing may be unpacked into the download directory itself"
    );
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .expect("the download directory can be read")
        .map(|e| e.expect("an entry").file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from(job_directory_name())]);
}

#[test]
fn with_a_job_subdirectory_a_kept_tar_is_in_the_directory_of_the_job() {
    let env = TestEnv::with_session();
    let payload = "giant-squid integration test payload";
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        payload.len() as u64,
        &sha1_hex(payload.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        keep_tar: true,
        job_subdirectory: true,
        ..options(&dir_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    let written = std::fs::read(dir.path().join(job_directory_name()).join(DOWNLOAD_FILE))
        .expect("the tar should be in the directory of the job");
    assert_eq!(written, payload.as_bytes());
    assert!(!dir.path().join(DOWNLOAD_FILE).exists());
}

#[test]
fn an_obs_id_download_uses_the_directory_of_the_job_that_it_finds() {
    let env = TestEnv::with_session();
    let payload = "giant-squid integration test payload";
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(payload);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        payload.len() as u64,
        &sha1_hex(payload.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        keep_tar: true,
        job_subdirectory: true,
        ..options(&dir_path)
    };
    let obs_id = TEST_OBS_ID.parse().expect("the test obsid should parse");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_obs(obs_id, &opts)
        .expect("the download should succeed");

    assert!(dir
        .path()
        .join(job_directory_name())
        .join(DOWNLOAD_FILE)
        .is_file());
}

/// Two jobs of one observation make files of the same name. In one directory
/// the second download would meet the files of the first.
#[test]
fn the_files_of_two_jobs_of_one_observation_do_not_meet() {
    let env = TestEnv::with_session();
    let first_tar = tar_containing("1065880128.metafits", "FIRST JOB: A LONGER CONTENTS");
    let second_tar = tar_containing("1065880128.metafits", "SECOND JOB");
    let first_path = "/downloads/1065880128_12345_meta.tar";
    let second_path = "/downloads/1065880128_12346_meta.tar";
    env.server.mock(|when, then| {
        when.method(GET).path(first_path);
        then.status(200).body(&first_tar);
    });
    env.server.mock(|when, then| {
        when.method(GET).path(second_path);
        then.status(200).body(&second_tar);
    });
    env.mock_get_jobs(vec![
        ready_job_with_id(
            12345,
            &env.server.url(first_path),
            first_tar.len() as u64,
            &sha1_hex(first_tar.as_bytes()),
        ),
        ready_job_with_id(
            12346,
            &env.server.url(second_path),
            second_tar.len() as u64,
            &sha1_hex(second_tar.as_bytes()),
        ),
    ]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        job_subdirectory: true,
        ..options(&dir_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    for job_id in [12345, 12346] {
        let job_id = crate::MwaAsvoJobId::new(job_id).expect("a Job ID");
        client
            .download_job(job_id, &opts)
            .expect("the download should succeed");
    }

    let read = |job: &str| {
        std::fs::read_to_string(dir.path().join(job).join("1065880128.metafits"))
            .expect("each job has its own file")
    };
    assert_eq!(read("12345"), "FIRST JOB: A LONGER CONTENTS");
    assert_eq!(read("12346"), "SECOND JOB");
}

#[test]
fn without_a_job_subdirectory_no_directory_is_made_for_the_job() {
    let env = TestEnv::with_session();
    let tar = tar_containing("1065880128.metafits", "METAFITS CONTENTS");
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(&tar);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        tar.len() as u64,
        &sha1_hex(tar.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir_path),
        )
        .expect("the download should succeed");

    assert!(dir.path().join("1065880128.metafits").is_file());
    assert!(!dir.path().join(job_directory_name()).exists());
}

#[test]
fn a_job_subdirectory_that_is_already_there_is_used_and_its_files_are_kept() {
    let env = TestEnv::with_session();
    let tar = tar_containing("1065880128.metafits", "METAFITS CONTENTS");
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body(&tar);
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        tar.len() as u64,
        &sha1_hex(tar.as_bytes()),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let job_dir = dir.path().join(job_directory_name());
    std::fs::create_dir(&job_dir).expect("could not make the job directory");
    std::fs::write(job_dir.join("notes.txt"), "mine").expect("could not write a file");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        job_subdirectory: true,
        ..options(&dir_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    assert_eq!(
        std::fs::read_to_string(job_dir.join("notes.txt")).unwrap(),
        "mine"
    );
    assert!(job_dir.join("1065880128.metafits").is_file());
}

#[cfg(unix)]
#[test]
fn a_job_subdirectory_that_is_a_symlink_is_refused() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body("payload");
    });
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        7,
        &sha1_hex(b"payload"),
    )]);
    let dir = TempDir::new().expect("could not create a download directory");
    let elsewhere = TempDir::new().expect("could not create a second directory");
    std::os::unix::fs::symlink(elsewhere.path(), dir.path().join(job_directory_name()))
        .expect("could not make the link");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        keep_tar: true,
        job_subdirectory: true,
        ..options(&dir_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the link should be refused");

    assert!(
        matches!(err, MwaAsvoError::SymlinkInDownloadDir { .. }),
        "{err:?}"
    );
    assert_eq!(file.calls(), 0, "nothing should be fetched");
    assert_eq!(
        std::fs::read_dir(elsewhere.path()).unwrap().count(),
        0,
        "nothing may be written where the link points"
    );
}

#[test]
fn a_job_subdirectory_needs_the_download_directory_to_exist() {
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![ready_job_serving(
        &env.server.url(DOWNLOAD_PATH),
        7,
        &sha1_hex(b"payload"),
    )]);
    let dir = TempDir::new().expect("could not create a temporary directory");
    let missing = dir.path().join("no_such_directory");
    let missing_path = missing.display().to_string();
    let opts = DownloadOptions {
        job_subdirectory: true,
        ..options(&missing_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect_err("the download directory is missing");

    assert!(
        err.to_string()
            .contains("cannot open the download directory"),
        "{err}"
    );
    assert!(!missing.exists(), "the download directory is not made");
}

/// A Scratch job is moved into the download directory in the folder that the
/// MWA ASVO named for the job, so it is not put in a second directory.
#[test]
fn a_scratch_job_is_not_put_in_a_job_subdirectory() {
    let scratch = TempDir::new().expect("could not create a scratch directory");
    let job_dir = scratch.path().join("12345");
    std::fs::create_dir(&job_dir).expect("could not create the job directory");
    std::fs::write(job_dir.join("a.fits"), "data").expect("could not write a file");
    let env = TestEnv::with_session();
    env.mock_get_jobs(vec![ready_job_with_file(json!({
        "type": "scratch",
        "path": job_dir.display().to_string(),
        "size": 4
    }))]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        job_subdirectory: true,
        ..options(&dir_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the move should succeed");

    assert!(dir.path().join("12345").join("a.fits").is_file());
    assert!(!dir.path().join("12345").join("12345").exists());
}

// ---------------------------------------------------------------------------
// Download links that have expired
// ---------------------------------------------------------------------------

/// `Expires` of a signed URL that ended long ago (2001-09-09T01:46:40Z).
const EXPIRES_LONG_AGO: &str = "1000000000";
/// A little later, for the newer of two expired jobs (2004-11-09T11:33:20Z).
const EXPIRES_LONG_AGO_LATER: &str = "1100000000";
/// `Expires` of a signed URL that has not ended (2100-01-01T00:00:00Z).
const EXPIRES_FAR_AWAY: &str = "4102444800";

/// A completed job whose one Acacia file is at `url`.
fn completed_job_at(job_id: i64, url: &str) -> Value {
    let mut detail = job_detail(job_id, TEST_OBS_ID, "completed", 1);
    detail["product"] = json!({
        "files": [{ "type": "acacia", "url": url, "size": 7, "sha1": sha1_hex(b"payload") }]
    });
    detail
}

#[test]
fn a_job_whose_links_have_expired_is_refused_before_any_request() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body("payload");
    });
    let url = format!(
        "{}?Expires={EXPIRES_LONG_AGO}",
        env.server.url(DOWNLOAD_PATH)
    );
    env.mock_get_jobs(vec![completed_job_at(TEST_JOB_ID as i64, &url)]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let err = client
        .download_job(
            crate::test_config::TEST_MWA_ASVO_JOB_ID,
            &options(&dir.path().display().to_string()),
        )
        .expect_err("the expired job should be refused");

    assert!(
        matches!(
            &err,
            MwaAsvoError::JobExpired { job_id, expired }
                if *job_id == crate::test_config::TEST_MWA_ASVO_JOB_ID
                    && *expired == Some("2001-09-09T01:46:40Z".parse().expect("a time"))
        ),
        "{err:?}"
    );
    let message = err.to_string();
    assert!(
        message.contains("expired on 2001-09-09T01:46:40Z"),
        "{message}"
    );
    assert!(message.contains("Resubmit the job"), "{message}");
    assert!(!message.contains("allow-resubmit"), "{message}");
    assert_eq!(file.calls(), 0);
}

#[test]
fn a_job_whose_links_have_not_expired_is_downloaded() {
    let env = TestEnv::with_session();
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body("payload");
    });
    let url = format!(
        "{}?Expires={EXPIRES_FAR_AWAY}",
        env.server.url(DOWNLOAD_PATH)
    );
    env.mock_get_jobs(vec![completed_job_at(TEST_JOB_ID as i64, &url)]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        keep_tar: true,
        ..options(&dir_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    client
        .download_job(crate::test_config::TEST_MWA_ASVO_JOB_ID, &opts)
        .expect("the download should succeed");

    assert_eq!(
        std::fs::read_to_string(dir.path().join(DOWNLOAD_FILE)).expect("the file"),
        "payload"
    );
}

#[test]
fn an_obs_id_is_downloaded_from_its_job_whose_links_work() {
    let env = TestEnv::with_session();
    env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body("payload");
    });
    let expired = format!(
        "{}?Expires={EXPIRES_LONG_AGO}",
        env.server.url(DOWNLOAD_PATH)
    );
    let fresh = format!(
        "{}?Expires={EXPIRES_FAR_AWAY}",
        env.server.url(DOWNLOAD_PATH)
    );
    env.mock_get_jobs(vec![
        completed_job_at(7, &expired),
        completed_job_at(8, &fresh),
    ]);
    let dir = TempDir::new().expect("could not create a download directory");
    let dir_path = dir.path().display().to_string();
    let opts = DownloadOptions {
        keep_tar: true,
        ..options(&dir_path)
    };

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let obs_id = TEST_OBS_ID.parse().expect("the test obsid should parse");
    let job = client
        .download_obs(obs_id, &opts)
        .expect("the job with working links should be downloaded");

    assert_eq!(job.job_id().get(), 8);
}

#[test]
fn an_obs_id_whose_jobs_have_all_expired_names_the_newest() {
    let env = TestEnv::with_session();
    let file = env.server.mock(|when, then| {
        when.method(GET).path(DOWNLOAD_PATH);
        then.status(200).body("payload");
    });
    let older = format!(
        "{}?Expires={EXPIRES_LONG_AGO}",
        env.server.url(DOWNLOAD_PATH)
    );
    let newer = format!(
        "{}?Expires={EXPIRES_LONG_AGO_LATER}",
        env.server.url(DOWNLOAD_PATH)
    );
    env.mock_get_jobs(vec![
        completed_job_at(8, &newer),
        completed_job_at(7, &older),
    ]);
    let dir = TempDir::new().expect("could not create a download directory");

    let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
    let obs_id = TEST_OBS_ID.parse().expect("the test obsid should parse");
    let err = client
        .download_obs(obs_id, &options(&dir.path().display().to_string()))
        .expect_err("every job has expired");

    assert!(
        matches!(&err, MwaAsvoError::JobExpired { job_id, .. } if job_id.get() == 8),
        "{err:?}"
    );
    assert_eq!(file.calls(), 0);
}

/// What the file server (S3) sends for a signed URL that has expired.
const ACCESS_DENIED_BODY: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>AccessDenied</Code><Message></Message><RequestId>tx0000074cf9edd82510496-006ad6978a-417866515-default</RequestId><HostId>417866515-default-default</HostId></Error>";

#[test]
fn an_access_denied_answer_is_an_expired_link() {
    for (query, expired) in [
        // No `Expires` to read: the time is not known.
        ("", None),
        // The clock says the URL works, but the server says it does not.
        (
            "?Expires=4102444800",
            Some(
                "2100-01-01T00:00:00Z"
                    .parse::<jiff::Timestamp>()
                    .expect("a time"),
            ),
        ),
    ] {
        let env = TestEnv::with_session();
        env.server.mock(|when, then| {
            when.method(GET).path(DOWNLOAD_PATH);
            then.status(403).body(ACCESS_DENIED_BODY);
        });
        let url = format!("{}{query}", env.server.url(DOWNLOAD_PATH));
        env.mock_get_jobs(vec![completed_job_at(TEST_JOB_ID as i64, &url)]);
        let dir = TempDir::new().expect("could not create a download directory");

        let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
        let err = client
            .download_job(
                crate::test_config::TEST_MWA_ASVO_JOB_ID,
                &options(&dir.path().display().to_string()),
            )
            .expect_err("the 403 should fail the download");

        assert!(
            matches!(
                &err,
                MwaAsvoError::JobExpired { job_id, expired: found }
                    if *job_id == crate::test_config::TEST_MWA_ASVO_JOB_ID && *found == expired
            ),
            "{query}: {err:?}"
        );
        assert!(err.to_string().contains("Resubmit the job"), "{err}");
        // The URL is signed: neither the error nor its text shows it.
        assert!(!err.to_string().contains("Signature"), "{err}");
    }
}

// ---------------------------------------------------------------------------
// The order of the downloads of download_many
// ---------------------------------------------------------------------------

/// `threads` threads, as `download_many` takes them.
fn pool_of(threads: usize) -> std::num::NonZeroUsize {
    std::num::NonZeroUsize::new(threads).expect("at least one thread")
}

#[test]
fn run_in_order_gives_the_results_in_the_order_of_the_items() {
    use crate::mwa_asvo::download::run_in_order;

    let items: Vec<usize> = (0..20).collect();

    let results = run_in_order(
        pool_of(4),
        &items,
        std::time::Duration::ZERO,
        |index, item| {
            // The later items finish first.
            std::thread::sleep(std::time::Duration::from_millis(((20 - index) % 5) as u64));
            (index, item * 10)
        },
    );

    let expected: Vec<(usize, usize)> = (0..20).map(|i| (i, i * 10)).collect();
    assert_eq!(results, expected);
}

#[test]
fn run_in_order_runs_each_item_once() {
    use crate::mwa_asvo::download::run_in_order;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let runs = AtomicUsize::new(0);
    let items = vec![(); 50];

    let results = run_in_order(pool_of(4), &items, std::time::Duration::ZERO, |_, ()| {
        runs.fetch_add(1, Ordering::SeqCst);
    });

    assert_eq!(runs.load(Ordering::SeqCst), 50);
    assert_eq!(results.len(), 50);
}

/// The first items that start are the first items of the list. With
/// `par_iter`, four threads started at the items 0, 5, 10 and 15 of 20.
#[test]
fn run_in_order_starts_the_first_items_of_the_list_first() {
    use crate::mwa_asvo::download::run_in_order;
    use std::sync::Mutex;

    let started = Mutex::new(Vec::new());
    let items = vec![(); 20];

    run_in_order(
        pool_of(4),
        &items,
        std::time::Duration::ZERO,
        |index, ()| {
            started.lock().expect("the lock").push(index);
            // Long enough that the first four items are all running before the
            // fifth is taken.
            std::thread::sleep(std::time::Duration::from_millis(100));
        },
    );

    let started = started.into_inner().expect("the lock");
    let mut first_four = started[..4].to_vec();
    first_four.sort_unstable();
    assert_eq!(first_four, [0, 1, 2, 3], "started: {started:?}");
}

#[test]
fn run_in_order_with_one_thread_starts_the_items_in_their_order() {
    use crate::mwa_asvo::download::run_in_order;
    use std::sync::Mutex;

    let started = Mutex::new(Vec::new());
    let items = vec![(); 12];

    run_in_order(
        pool_of(1),
        &items,
        std::time::Duration::ZERO,
        |index, ()| {
            started.lock().expect("the lock").push(index);
        },
    );

    assert_eq!(
        started.into_inner().expect("the lock"),
        (0..12).collect::<Vec<usize>>()
    );
}

#[test]
fn run_in_order_never_runs_more_items_at_once_than_the_pool_has_threads() {
    use crate::mwa_asvo::download::run_in_order;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let running = AtomicUsize::new(0);
    let most = AtomicUsize::new(0);
    let items = vec![(); 16];

    run_in_order(pool_of(3), &items, std::time::Duration::ZERO, |_, ()| {
        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
        most.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(5));
        running.fetch_sub(1, Ordering::SeqCst);
    });

    assert!(most.load(Ordering::SeqCst) <= 3, "at most 3 at once");
}

// ---------------------------------------------------------------------------
// download_many
// ---------------------------------------------------------------------------

mod download_many {
    use std::num::NonZeroUsize;
    use std::sync::Mutex;

    use httpmock::prelude::*;
    use serde_json::Value;
    use tempfile::TempDir;

    use super::{ready_job_serving, sha1_hex, DOWNLOAD_PATH};
    use crate::mwa_asvo::{
        DownloadManyOptions, DownloadProgress, DownloadTarget, MwaAsvoClient, MwaAsvoError,
        DEFAULT_DOWNLOAD_BUFFER_SIZE,
    };
    use crate::obs_id::ObsId;
    use crate::test_common::*;
    use crate::test_config::{client_config, job_id, TEST_MWA_ASVO_JOB_ID};

    /// The contents of the file of the test job.
    const PAYLOAD: &str = "giant-squid download_many test payload";
    /// An Obs ID that no job has.
    const OTHER_OBS_ID: u64 = 1065880248;

    /// The job that serves [`PAYLOAD`], and the mock of its file.
    fn serve_file(env: &TestEnv) -> (Value, httpmock::Mock<'_>) {
        let file = env.server.mock(|when, then| {
            when.method(GET).path(DOWNLOAD_PATH);
            then.status(200).body(PAYLOAD);
        });
        let job = ready_job_serving(
            &env.server.url(DOWNLOAD_PATH),
            PAYLOAD.len() as u64,
            &sha1_hex(PAYLOAD.as_bytes()),
        );
        (job, file)
    }

    /// Keep-tar downloads into `dir`, two at a time, with no retry.
    fn options<P: AsRef<std::path::Path> + ?Sized>(dir: &P) -> DownloadManyOptions<'_> {
        DownloadManyOptions {
            keep_tar: true,
            no_resume: false,
            hash: true,
            download_dir: dir.as_ref(),
            job_subdirectory: false,
            buffer_size: DEFAULT_DOWNLOAD_BUFFER_SIZE,
            retry_duration: std::time::Duration::ZERO,
            concurrency: NonZeroUsize::new(2).expect("not zero"),
            progress: None,
            should_stop: None,
        }
    }

    fn obs_id() -> ObsId {
        TEST_OBS_ID
            .parse::<u64>()
            .ok()
            .and_then(|n| ObsId::validate(n).ok())
            .expect("a valid Obs ID")
    }

    /// A job given by its Job ID and by its Obs ID, and a repeated target,
    /// are each downloaded once.
    #[test]
    fn a_job_given_more_than_once_is_downloaded_once() {
        let env = TestEnv::with_session();
        let (job, file) = serve_file(&env);
        env.mock_get_jobs(vec![job]);
        let dir = TempDir::new().expect("a download directory");
        let dir_path = dir.path().display().to_string();
        let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
        let targets = [
            DownloadTarget::Job(TEST_MWA_ASVO_JOB_ID),
            DownloadTarget::Obs(obs_id()),
            DownloadTarget::Job(TEST_MWA_ASVO_JOB_ID),
        ];

        let results = client
            .download_many(&targets, &options(&dir_path))
            .expect("the downloads run");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, DownloadTarget::Job(TEST_MWA_ASVO_JOB_ID));
        assert!(results[0].1.is_ok(), "{:?}", results[0].1);
        assert_eq!(file.calls(), 1);
    }

    /// A failed download does not stop the others, and each result is at the
    /// place of its target.
    #[test]
    fn a_failed_download_does_not_stop_the_others() {
        let env = TestEnv::with_session();
        let (job, file) = serve_file(&env);
        env.mock_get_jobs(vec![job]);
        let dir = TempDir::new().expect("a download directory");
        let dir_path = dir.path().display().to_string();
        let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
        let other = ObsId::validate(OTHER_OBS_ID).expect("a valid Obs ID");
        let targets = [
            DownloadTarget::Obs(other),
            DownloadTarget::Job(TEST_MWA_ASVO_JOB_ID),
        ];

        let results = client
            .download_many(&targets, &options(&dir_path))
            .expect("the downloads run");

        assert_eq!(results.len(), 2);
        assert!(
            matches!(results[0].1, Err(MwaAsvoError::NoObsId(_))),
            "{:?}",
            results[0].1
        );
        assert!(results[1].1.is_ok(), "{:?}", results[1].1);
        assert_eq!(file.calls(), 1);
    }

    /// A Job ID that is not in the job list (an older job) is got by its ID.
    #[test]
    fn a_job_that_is_not_in_the_job_list_is_got_by_its_job_id() {
        let env = TestEnv::with_session();
        let (job, file) = serve_file(&env);
        // Before the job list mock, whose `GET` of any other Job ID is a 404.
        env.server.mock(|when, then| {
            when.method(GET).path(format!("/api/v2/jobs/{TEST_JOB_ID}"));
            then.status(200)
                .header("content-type", "application/json")
                .json_body(job);
        });
        env.mock_get_jobs(vec![]);
        let dir = TempDir::new().expect("a download directory");
        let dir_path = dir.path().display().to_string();
        let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");

        let results = client
            .download_many(
                &[DownloadTarget::Job(TEST_MWA_ASVO_JOB_ID)],
                &options(&dir_path),
            )
            .expect("the downloads run");

        assert!(results[0].1.is_ok(), "{:?}", results[0].1);
        assert_eq!(file.calls(), 1);
    }

    /// The progress callback is given the index of the download.
    #[test]
    fn the_progress_callback_is_given_the_index_of_the_download() {
        let env = TestEnv::with_session();
        let (job, _file) = serve_file(&env);
        env.mock_get_jobs(vec![job]);
        let dir = TempDir::new().expect("a download directory");
        let dir_path = dir.path().display().to_string();
        let client = MwaAsvoClient::new(client_config(&env)).expect("client should be created");
        let indexes = Mutex::new(Vec::new());
        let progress = |index: usize, event: DownloadProgress| {
            if matches!(event, DownloadProgress::Started { .. }) {
                indexes.lock().expect("the lock").push(index);
            }
        };
        let opts = DownloadManyOptions {
            progress: Some(&progress),
            ..options(&dir_path)
        };

        client
            .download_many(&[DownloadTarget::Job(job_id(TEST_JOB_ID))], &opts)
            .expect("the downloads run");

        assert_eq!(indexes.into_inner().expect("the lock"), [0]);
    }
}

/// A file name that is not safe is refused with an error that names it. On
/// Unix, a download URL cannot give such a name (the URL parser removes `.`
/// and `..`), so the check is called here directly.
#[test]
fn an_unsafe_download_file_name_is_refused() {
    use super::check_file_name;

    let job_id = crate::test_config::TEST_MWA_ASVO_JOB_ID;
    assert!(check_file_name(job_id, "a.tar").is_ok());
    let err = check_file_name(job_id, "..").expect_err("'..' is not a file name");
    assert!(
        matches!(&err, MwaAsvoError::InvalidJob { id, .. } if *id == job_id),
        "{err:?}"
    );
    assert!(err.to_string().contains("\"..\""), "{err}");
}

/// The file name from a download URL is one normal path part.
#[test]
fn a_download_file_name_is_one_safe_path_part() {
    use super::is_safe_file_name;

    for name in ["1065880128_12345_meta.tar", "a.tar", "%2E%2E"] {
        assert!(is_safe_file_name(name), "{name:?} should be safe");
    }
    for name in ["", ".", "..", "a/b.tar", "/a.tar"] {
        assert!(!is_safe_file_name(name), "{name:?} should not be safe");
    }
}

/// On Windows, a drive, an alternate data stream and a device name are not
/// safe, in a download file name and in a tar entry.
#[cfg(windows)]
#[test]
fn a_windows_drive_stream_or_device_name_is_not_safe() {
    use super::{entry_target, is_safe_file_name, EntryTarget};

    let dir = TempDir::new().expect("could not create a download directory");
    for name in ["C:evil.tar", "x.tar:stream", "CON", "nul.tar", "Lpt1 .dat"] {
        assert!(!is_safe_file_name(name), "{name:?} should not be safe");
        assert!(
            matches!(
                entry_target(dir.path(), std::path::Path::new(name)),
                EntryTarget::Skip
            ),
            "the tar entry {name:?} should be skipped"
        );
    }
    assert!(is_safe_file_name("console.tar"));
}
