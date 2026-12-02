// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! The giant-squid command line interface.
//!
//! The clap definition lives in the library rather than in `src/bin` so that
//! it can be exercised directly by tests: every invocation form can be
//! parsed with `Args::try_parse_from` and the resulting request body checked
//! without contacting an MWA ASVO server. The binary is left with dispatch
//! and I/O only.

mod json_output;
pub mod legacy_json;
pub mod params;
pub mod run;
mod stdin_ids;
pub mod table;
pub mod value_enums;

#[cfg(test)]
mod tests;

/// Write `text` and a newline to standard output, as `println!` does.
///
/// A closed pipe is not an error: the reader (for example `head`) has ended
/// and wants no more output. `println!` panics for a closed pipe, because
/// Rust ignores `SIGPIPE`.
///
/// # Errors
///
/// An error of the write other than a closed pipe.
pub(crate) fn print_line(text: impl std::fmt::Display) -> std::io::Result<()> {
    use std::io::Write;
    match writeln!(std::io::stdout().lock(), "{text}") {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

use std::num::NonZeroU64;
use std::path::PathBuf;

use clap::builder::styling::{AnsiColor, Styles};
use clap::builder::ArgPredicate;
use clap::{ArgAction, Parser};
use jiff::Timestamp;

use crate::mwa_asvo::api::openapi::{MWA_ASVO_API_VERSION, OPENAPI_VERSION};
use crate::mwa_asvo::{JobState, JobType, SortBy};
use params::{
    fields_long_help, list_days_default, parse_days, parse_field, parse_jobs_limit, parse_utc_time,
    ConversionJobArgs, DownloadJobArgs, ImagingFromJobArgs, ImagingJobArgs, SubmitDownloadArgs,
    VoltageJobArgs,
};
use value_enums::SchemaEnumParser;

/// The name of the program, which `--version` prints. Without it, clap
/// prints the name of the crate (`mwa_giant_squid`).
pub const PROGRAM_NAME: &str = "giant-squid";

/// The text that `--version` prints after the name of the program: the
/// version of giant-squid, then the version of the MWA ASVO API and of the
/// OpenAPI specification that the library was generated from.
fn version_text() -> String {
    format!(
        "{}\nMWA ASVO API {MWA_ASVO_API_VERSION}\nOpenAPI {OPENAPI_VERSION}",
        env!("CARGO_PKG_VERSION")
    )
}

/// A deprecated command: it still works, but it is hidden from the help,
/// and it logs a warning (no warning with `--json`, which logs nothing).
pub struct DeprecatedCommand {
    /// The name of the command, for example `submit-vis`.
    pub name: &'static str,
    /// What to use instead, for example `submit-download`.
    pub replacement: &'static str,
}

/// The name of the deprecated `submit-vis` command.
pub const COMMAND_SUBMIT_VIS: &str = "submit-vis";
/// The name of the deprecated `submit-conv` command.
pub const COMMAND_SUBMIT_CONV: &str = "submit-conv";
/// The name of the deprecated `submit-meta` command.
pub const COMMAND_SUBMIT_META: &str = "submit-meta";
/// The name of the deprecated `submit-volt` command.
pub const COMMAND_SUBMIT_VOLT: &str = "submit-volt";
/// The name of the deprecated `submit-bf` command.
pub const COMMAND_SUBMIT_BF: &str = "submit-bf";

/// The deprecated commands, in the order of the help.
pub const DEPRECATED_COMMANDS: [DeprecatedCommand; 5] = [
    DeprecatedCommand {
        name: COMMAND_SUBMIT_VIS,
        replacement: "submit-download",
    },
    DeprecatedCommand {
        name: COMMAND_SUBMIT_CONV,
        replacement: "submit-preprocess",
    },
    DeprecatedCommand {
        name: COMMAND_SUBMIT_META,
        replacement: "submit-download --only-metadata",
    },
    DeprecatedCommand {
        name: COMMAND_SUBMIT_VOLT,
        replacement: "submit-download with --offset and --duration",
    },
    DeprecatedCommand {
        name: COMMAND_SUBMIT_BF,
        replacement: "submit-download",
    },
];

/// The deprecated command `name`.
///
/// # Panics
///
/// If `name` is not in [`DEPRECATED_COMMANDS`]: a bug.
pub fn deprecated_command(name: &str) -> &'static DeprecatedCommand {
    DEPRECATED_COMMANDS
        .iter()
        .find(|command| command.name == name)
        .unwrap_or_else(|| panic!("BUG: {name} is not a deprecated command"))
}

/// The warning that a deprecated command logs when it runs.
pub fn deprecated_command_warning(command: &DeprecatedCommand) -> String {
    format!(
        "{} is deprecated and will be removed in a later release. Use {}.",
        command.name, command.replacement
    )
}

/// The end of the main help: the deprecated commands, which the list of
/// commands does not show, with what to use instead.
fn deprecated_commands_help() -> String {
    let width = DEPRECATED_COMMANDS
        .iter()
        .map(|command| command.name.len())
        .max()
        .unwrap_or(0);
    let lines: Vec<String> = DEPRECATED_COMMANDS
        .iter()
        .map(|command| format!("  {:width$}  Use {}", command.name, command.replacement))
        .collect();
    format!(
        "Deprecated commands (they still work, and have their own --help):\n{}",
        lines.join("\n")
    )
}

/// The colours of the help and of clap's messages. clap's own default has
/// no colours (only bold and underline), so the help looks monochrome; these
/// are the colours that cargo uses. They are shown only on a terminal
/// (`ColorChoice::Auto`), and not when `NO_COLOR` is set.
pub const HELP_STYLES: Styles = Styles::styled()
    .header(AnsiColor::Green.on_default().bold())
    .usage(AnsiColor::Green.on_default().bold())
    .literal(AnsiColor::Cyan.on_default().bold())
    .placeholder(AnsiColor::Cyan.on_default())
    .error(AnsiColor::Red.on_default().bold())
    .valid(AnsiColor::Cyan.on_default().bold())
    .invalid(AnsiColor::Yellow.on_default().bold());

const ABOUT: &str = r#"The official MWA ASVO command-line client to download data from the Murchison Widefield Array.
Source:   https://github.com/MWATelescope/giant-squid
MWA ASVO: https://asvo.mwatelescope.org"#;

/// The options that every submit command has (except the Obs IDs, whose
/// help differs between commands).
#[derive(clap::Args, Debug, Clone)]
pub struct SubmitOptions {
    /// Do not exit giant-squid until the specified Obs IDs are ready for
    /// download.
    #[arg(short, long)]
    pub wait: bool,

    /// Don't actually submit; print information on what would've happened
    /// instead.
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Print each submitted job's response from the MWA ASVO as one line
    /// of JSON on stdout, and each error as an MWA ASVO ErrorResponse
    /// with the obs_id. No logs are printed.
    #[arg(short, long)]
    pub json: bool,

    /// The verbosity of the program. The default is to print high-level
    /// information. Cannot be used with --json.
    #[arg(short, long, action=ArgAction::Count, conflicts_with = "json")]
    pub verbosity: u8,
}

#[derive(Parser, Debug)]
#[command(name = PROGRAM_NAME, author, about = ABOUT, version = version_text(), color = clap::ColorChoice::Auto, styles = HELP_STYLES, propagate_version = true, after_help = deprecated_commands_help())]
pub enum Args {
    /// List your current and recent MWA ASVO jobs
    #[command(alias = "l")]
    List {
        /// Print the jobs as a simple JSON.
        /// An error is printed as one line of JSON (an MWA ASVO
        /// ErrorResponse), and no logs are printed.
        #[arg(short, long)]
        json: bool,

        /// Print the jobs as JSON in the old format of giant-squid before
        /// 3.0.0 (camelCase keys: obsid, jobId, jobType, jobState, fileUrl,
        /// ...). Deprecated: this option will be removed in a later
        /// release. Use --json.
        #[arg(long, conflicts_with = "json")]
        legacy_json: bool,

        /// Print only the Job ID of each job, one on each line, in the order
        /// of the list, and no table. It is the input of `download`,
        /// `cancel` and `wait`, which read it on standard input when given
        /// `-`: for example `giant-squid list --job-states completed --ids |
        /// giant-squid download -`. A list with no job prints nothing.
        #[arg(long, conflicts_with_all = ["json", "legacy_json"])]
        ids: bool,

        /// The verbosity of the program. The default is to print high-level
        /// information. Cannot be used with --json or --legacy-json.
        #[arg(short, long, action=ArgAction::Count, conflicts_with_all = ["json", "legacy_json"])]
        verbosity: u8,

        /// Show only the jobs in these states (comma separated). The case,
        /// hyphens and underscores do not matter.
        #[arg(long, id = "JOB_STATE", alias = "states", value_delimiter = ',', value_parser = SchemaEnumParser::<JobState>::new())]
        job_states: Vec<JobState>,

        /// Show only the jobs of these types (comma separated). The case,
        /// hyphens and underscores do not matter.
        #[arg(long, id = "JOB_TYPE", alias = "types", value_delimiter = ',', value_parser = SchemaEnumParser::<JobType>::new())]
        job_types: Vec<JobType>,

        /// Disables colouring of output. Useful when you have a non-black terminal background for example
        #[arg(long)]
        no_colour: bool,

        /// Only fetch jobs from the past N days (1 to 30). Cannot be used with
        /// --date-from or --date-to, which select the jobs by date instead
        // With a date, `days` has no default: the request then has
        // `"days": null`, so that the dates select the jobs.
        #[arg(
            long,
            default_value = list_days_default().to_string(),
            default_value_ifs = [
                ("date_from", ArgPredicate::IsPresent, None::<&str>),
                ("date_to", ArgPredicate::IsPresent, None::<&str>),
            ],
            value_parser = parse_days,
            conflicts_with_all = ["date_from", "date_to"],
        )]
        days: Option<NonZeroU64>,

        /// Only jobs created at or after this time: RFC 3339 (for example
        /// 2026-09-01T00:00:00Z) or a date (2026-09-01, midnight UTC).
        #[arg(long, value_parser = parse_utc_time)]
        date_from: Option<Timestamp>,

        /// Only jobs created at or before this time: RFC 3339 or a date
        /// (midnight UTC).
        #[arg(long, value_parser = parse_utc_time)]
        date_to: Option<Timestamp>,

        /// The column to sort the jobs by.
        #[arg(long, value_parser = SchemaEnumParser::<SortBy>::new())]
        sort_by: Option<SortBy>,

        /// Show at most this many jobs (at least 1): the first ones, in the
        /// order of --sort-by. The default is every job that matches.
        #[arg(long, value_parser = parse_jobs_limit)]
        limit: Option<NonZeroU64>,

        /// Add a column to the table for each of these job fields (comma
        /// separated).
        #[arg(long, value_delimiter = ',', value_parser = parse_field, long_help = fields_long_help(), conflicts_with_all = ["json", "legacy_json", "ids"])]
        fields: Vec<String>,

        /// Wrap the text of a cell, so that the table shows all of it. By
        /// default, each row of the table is one line: a line break in a cell
        /// is a space, and on a terminal a cell that is too long for the
        /// terminal width is cut and ends with `...`.
        #[arg(long, conflicts_with_all = ["json", "legacy_json", "ids"])]
        wrap: bool,

        /// Job IDs or Obs IDs to filter by. Files containing Job IDs or
        /// Obs IDs are also accepted.
        #[arg(id = "JOB_ID_OR_OBS_ID")]
        job_ids_or_obs_ids: Vec<String>,
    },

    /// Download an MWA ASVO job
    #[command(alias = "d")]
    Download {
        /// Which dir should downloads be written to. Each job goes into a
        /// directory of its own below it, named for the Job ID (for example
        /// `-d /data` gives `/data/12345`), unless you use --no-job-subdir.
        #[arg(short, long, default_value = ".")]
        download_dir: String,

        /// Download the files of every job into the download directory
        /// itself, as giant-squid did before 3.0.0, and not into a directory
        /// for each job. The files of two jobs of the same observation then
        /// share a directory. This has no effect on a Scratch job, which is
        /// moved into the download directory in its own folder.
        #[arg(long)]
        no_job_subdir: bool,

        /// Acacia delivery jobs only: Don't untar the contents of your download.
        #[arg(short, long, visible_alias("keep-zip"))]
        keep_tar: bool,

        /// Do not resume a partial download: download it again from the start. A complete keep-tar file that matches the MWA ASVO hash is still skipped. Without this option, a rerun after an interruption carries on where it stopped, with or without --keep-tar.
        #[arg(short = 'r', long)]
        no_resume: bool,

        /// Download up to this number of jobs concurrently. 2-4 is a good number for most users. Set this to 0 to use the number of CPU cores your machine has
        #[arg(short = 'c', long, default_value_t = crate::DEFAULT_CONCURRENT_DOWNLOADS.get())]
        concurrent_downloads: usize,

        /// Don't verify the downloaded contents against the upstream hash. The hash is still checked when a download is resumed (after a failed attempt or from an earlier run), and when a complete --keep-tar file is already on disk.
        #[arg(long)]
        skip_hash: bool,

        // Does nothing: hash check is enabled by default. This is for backwards compatibility.
        #[arg(long, hide = true)]
        hash: bool,

        /// Don't actually download; print information on what would've happened
        /// instead.
        #[arg(short = 'n', long)]
        dry_run: bool,

        /// The verbosity of the program. The default is to print high-level
        /// information. Cannot be used with --json.
        #[arg(short, long, action=ArgAction::Count, conflicts_with = "json")]
        verbosity: u8,

        /// Print the result of each download as one line of JSON on stdout,
        /// in the order of the Job IDs and then the Obs IDs: status, job_id,
        /// obs_id and message for a success, status "failed" and an MWA ASVO
        /// ErrorResponse with the job_id or obs_id for a failure. No logs or
        /// progress bars are printed.
        #[arg(short, long)]
        json: bool,

        /// The Job IDs or Obs IDs to be downloaded. Files containing Job IDs or
        /// Obs IDs are also accepted. `-` reads standard input: the output of
        /// `giant-squid list --ids` or `giant-squid list --json` (every job
        /// in it is downloaded, so filter the list first, for example with
        /// --job-states), or IDs that spaces or lines separate. It can be
        /// used with other IDs.
        #[arg(id = "JOB_ID_OR_OBS_ID")]
        job_ids_or_obs_ids: Vec<String>,
    },

    /// Submit MWA ASVO jobs to download MWA data
    ///
    /// The data can be raw visibilities, metadata, voltages or beamformer
    /// files. The MWA ASVO finds the kind of data from the observation.
    // Without this, clap reads "--offset -1" as an unknown "-1" flag, not
    // as a value, and the offset's range check is never reached.
    #[command(alias = "sd", allow_negative_numbers = true)]
    SubmitDownload {
        #[command(flatten)]
        download: SubmitDownloadArgs,

        #[command(flatten)]
        submit: SubmitOptions,

        /// The Obs IDs to be submitted. Files containing Obs IDs are also
        /// accepted.
        #[arg(id = "OBS_ID")]
        obs_ids: Vec<String>,
    },

    /// Submit MWA ASVO jobs to download MWA raw visibilities. Deprecated: use
    /// submit-download.
    #[command(alias = "sv", hide = true)]
    SubmitVis {
        #[command(flatten)]
        download: DownloadJobArgs,

        #[command(flatten)]
        submit: SubmitOptions,

        /// The Obs IDs to be submitted. Files containing Obs IDs are also
        /// accepted.
        #[arg(id = "OBS_ID")]
        obs_ids: Vec<String>,
    },

    /// Submit MWA ASVO preprocessing/conversion jobs
    // Declination and robustness are legitimately negative, and without
    // this clap reads "--custom-centre-dec -26.7" as an unknown "-2" flag.
    #[command(alias = "sp", allow_negative_numbers = true)]
    SubmitPreprocess {
        #[command(flatten)]
        conv: ConversionJobArgs,

        #[command(flatten)]
        submit: SubmitOptions,

        /// The Obs IDs to be submitted. Files containing Obs IDs are also
        /// accepted.
        #[arg(id = "OBS_ID")]
        obs_ids: Vec<String>,
    },

    /// Submit MWA ASVO preprocessing/conversion jobs. Deprecated: use
    /// submit-preprocess.
    // Negative numbers are allowed, as for `SubmitPreprocess`.
    #[command(alias = "sc", allow_negative_numbers = true, hide = true)]
    SubmitConv {
        #[command(flatten)]
        conv: ConversionJobArgs,

        #[command(flatten)]
        submit: SubmitOptions,

        /// The Obs IDs to be submitted. Files containing Obs IDs are also
        /// accepted.
        #[arg(id = "OBS_ID")]
        obs_ids: Vec<String>,
    },

    /// Submit MWA ASVO imaging jobs
    // Negative numbers are allowed, as for `SubmitPreprocess`.
    #[command(alias = "si", allow_negative_numbers = true)]
    SubmitImage {
        #[command(flatten)]
        image: ImagingJobArgs,

        #[command(flatten)]
        submit: SubmitOptions,

        /// The Obs IDs to submit for imaging. Files containing Obs IDs are
        /// also accepted. All Obs IDs in one invocation share the same
        /// parameters above.
        #[arg(id = "OBS_ID")]
        obs_ids: Vec<String>,
    },

    /// Submit MWA ASVO imaging jobs from an existing conversion job.
    /// Unlike submit-image, this skips the conversion step and images
    /// directly from the output of a previous conversion job.
    // Negative numbers are allowed, as for `SubmitPreprocess`.
    #[command(alias = "sifj", allow_negative_numbers = true)]
    SubmitImageFromJob {
        #[command(flatten)]
        image: ImagingFromJobArgs,

        #[command(flatten)]
        submit: SubmitOptions,
    },

    /// Submit MWA ASVO jobs to download MWA metadata — metafits (with PPDs
    /// for each tile) and RFI flags (if available). Deprecated: use
    /// submit-download --only-metadata.
    #[command(alias = "sm", hide = true)]
    SubmitMeta {
        #[command(flatten)]
        download: DownloadJobArgs,

        #[command(flatten)]
        submit: SubmitOptions,

        /// The Obs IDs to be submitted. Files containing Obs IDs are also
        /// accepted.
        #[arg(id = "OBS_ID")]
        obs_ids: Vec<String>,
    },

    /// Submit MWA ASVO jobs to download MWA voltages. Deprecated: use
    /// submit-download with --offset and --duration.
    // Negative numbers are allowed, as for `SubmitDownload`.
    #[command(alias = "st", allow_negative_numbers = true, hide = true)]
    SubmitVolt {
        #[command(flatten)]
        volt: VoltageJobArgs,

        #[command(flatten)]
        submit: SubmitOptions,

        /// The Obs IDs to be submitted. Files containing Obs IDs are also
        /// accepted.
        #[arg(id = "OBS_ID")]
        obs_ids: Vec<String>,
    },

    /// Submit MWA ASVO jobs to download MWA beamformer files (vdif,hdr,fil).
    /// Deprecated: use submit-download.
    #[command(alias = "sb", hide = true)]
    SubmitBf {
        #[command(flatten)]
        bf: DownloadJobArgs,

        #[command(flatten)]
        submit: SubmitOptions,

        /// The Obs IDs to be submitted. Files containing Obs IDs are also
        /// accepted.
        #[arg(id = "OBS_ID")]
        obs_ids: Vec<String>,
    },

    /// Submit the MWA ASVO jobs in a manta-ray-client CSV file.
    ///
    /// Each line of the file is one job, as for `mwa_client -c`: for example
    /// `obs_id=1349904240, job_type=d, download_type=vis`. Every line is
    /// checked before any job is submitted, so a mistake in the file submits
    /// nothing. A key that a line does not give has the default of the
    /// MWA ASVO. A line that gives no delivery or delivery format uses
    /// GIANT_SQUID_DELIVERY and GIANT_SQUID_DELIVERY_FORMAT, if they are set.
    // Negative numbers are allowed, as for `SubmitPreprocess`.
    #[command(alias = "scsv", allow_negative_numbers = true)]
    SubmitCsv {
        #[command(flatten)]
        submit: SubmitOptions,

        /// Allow resubmitting a job even if an identical one has completed,
        /// for the lines that do not have an allow_resubmit key.
        #[arg(short = 'r', long)]
        allow_resubmit: bool,

        /// The manta-ray-client CSV file.
        #[arg(id = "FILE")]
        file: PathBuf,
    },

    /// Wait for MWA ASVO jobs to complete, then print them
    #[command(alias = "w")]
    Wait {
        /// Print the jobs as a simple JSON after waiting.
        /// An error is printed as one line of JSON (an MWA ASVO
        /// ErrorResponse), and no logs are printed.
        #[arg(short, long)]
        json: bool,

        /// Print the jobs as JSON in the old format of giant-squid before
        /// 3.0.0 (camelCase keys: obsid, jobId, jobType, jobState, fileUrl,
        /// ...). Deprecated: this option will be removed in a later
        /// release. Use --json.
        #[arg(long, conflicts_with = "json")]
        legacy_json: bool,

        /// The verbosity of the program. The default is to print high-level
        /// information. Cannot be used with --json or --legacy-json.
        #[arg(short, long, action=ArgAction::Count, conflicts_with_all = ["json", "legacy_json"])]
        verbosity: u8,

        /// Disables colouring of output. Useful when you have a non-black terminal background for example
        #[arg(long)]
        no_colour: bool,

        /// Wrap the text of a cell, so that the table shows all of it. By
        /// default, each row of the table is one line: a line break in a cell
        /// is a space, and on a terminal a cell that is too long for the
        /// terminal width is cut and ends with `...`.
        #[arg(long, conflicts_with_all = ["json", "legacy_json"])]
        wrap: bool,

        /// The Job IDs to wait for. Files containing Job IDs are also
        /// accepted. `-` reads standard input: the output of
        /// `giant-squid list --ids` or `giant-squid list --json` (every job
        /// in it is waited for), or Job IDs that spaces or lines separate.
        /// It can be used with other IDs.
        #[arg(id = "JOB_ID")]
        jobs: Vec<String>,
    },

    /// Cancel MWA ASVO jobs
    #[command(alias = "c")]
    Cancel {
        /// Don't actually cancel; print information on what would've happened
        /// instead.
        #[arg(short = 'n', long)]
        dry_run: bool,

        /// Print the MWA ASVO's reply to each cancel request as one line of
        /// JSON on stdout, and each error as an MWA ASVO ErrorResponse with
        /// the job_id. No logs are printed.
        #[arg(short, long)]
        json: bool,

        /// The verbosity of the program. The default is to print high-level
        /// information. Cannot be used with --json.
        #[arg(short, long, action=ArgAction::Count, conflicts_with = "json")]
        verbosity: u8,

        /// The Job IDs to be cancelled. Files containing Job IDs are also
        /// accepted. `-` reads standard input: the output of
        /// `giant-squid list --ids` or `giant-squid list --json`. Every job
        /// in it is cancelled, so filter the list first, for example with
        /// --job-states, and check it with --dry-run. It can be used with
        /// other IDs.
        #[arg(id = "JOB_ID")]
        jobs: Vec<String>,
    },
}
