# mwa-giant-squid: giant-squid for Python

`mwa-giant-squid` is a new Python module for the [MWA ASVO](https://asvo.mwatelescope.org/). It is the
[giant-squid](https://github.com/MWATelescope/giant-squid) Rust library with Python bindings. You
can use it to list, submit, cancel and download MWA ASVO jobs from your own Python code.

The package also installs the `giant-squid` command. It is the Rust `giant-squid` program, run inside the
module (see [The giant-squid command](#the-giant-squid-command)).

- Install name: `mwa-giant-squid`. Import name: `mwa_giant_squid`.
- Python 3.10 or later.
- The package has no Python dependencies.
- The module has type information (`.pyi` stubs and `py.typed`).

The module has the same API as the Rust library, with the same names.

The API reference (every class, method and argument, with types) is at
<https://mwatelescope.github.io/giant-squid/mwa_giant_squid.html>.

## Table of Contents

- [Install](#install)
- [The giant-squid command](#the-giant-squid-command)
- [Authentication](#authentication)
- [List jobs](#list-jobs)
  - [Obs IDs](#obs-ids)
- [Submit jobs](#submit-jobs)
  - [Submit one job for each of several Obs IDs](#submit-one-job-for-each-of-several-obs-ids)
  - [Submit the jobs of a manta-ray-client CSV file](#submit-the-jobs-of-a-manta-ray-client-csv-file)
    - [The steps of `submit_csv_file`](#the-steps-of-submit_csv_file)
- [Wait for jobs](#wait-for-jobs)
- [Download](#download)
  - [Resume and Ctrl-C](#resume-and-ctrl-c)
  - [Progress](#progress)
- [Errors](#errors)
- [Logging](#logging)
- [Threads](#threads)
- [Limits](#limits)

## Install

```bash
pip install mwa-giant-squid
```

`pip install` puts the `giant-squid` command on your `PATH` (in a virtual environment, in its `bin`
directory). If you also have the Rust `giant-squid`, the one that is first on `PATH` runs. Both read the
same environment variables and use the same session cache, so you can use either.

To build from source, you need Rust and [uv](https://docs.astral.sh/uv/):

```bash
git clone https://github.com/MWATelescope/giant-squid.git
cd giant-squid
uv sync
uv run giant-squid --version
```

## The giant-squid command

```bash
read -rs -p "MWA ASVO API key: " MWA_ASVO_API_KEY && export MWA_ASVO_API_KEY  # not saved in the shell history
giant-squid list
giant-squid submit-download 1065880128
giant-squid wait 12345
giant-squid download 12345
giant-squid list --job-states completed --ids | giant-squid download -  # IDs on standard input
```

The command is the Rust `giant-squid` program itself, not a copy of it. The module has the program's code
in it, and the `giant-squid` script that the install makes runs that code. So the sub-commands, short names,
options, defaults, environment variables, help, messages, colours and exit codes are those of the Rust
program. For what each one does, see the
[README](https://github.com/MWATelescope/giant-squid/blob/main/README.md) or run `giant-squid --help` and
`giant-squid <command> --help`. The commands are `list` (`l`), `download` (`d`), `submit-download` (`sd`),
`submit-preprocess` (`sp`), `submit-image` (`si`), `submit-image-from-job` (`sifj`), `submit-csv` (`scsv`),
`wait` (`w`) and `cancel` (`c`). The deprecated `submit-vis`, `submit-meta`, `submit-volt`, `submit-bf` and
`submit-conv` still work (see the
[README](https://github.com/MWATelescope/giant-squid/blob/main/README.md#deprecated-submit-commands)). `download`,
`cancel` and `wait` read their IDs from standard input when you give `-` (see the
[README](https://github.com/MWATelescope/giant-squid/blob/main/README.md#use-the-output-of-list-as-the-input-of-other-commands)).

The environment variables are `MWA_ASVO_API_KEY` (required), `MWA_ASVO_HOST`, `MWA_ASVO_API_TIMEOUT`,
`GIANT_SQUID_DELIVERY`, `GIANT_SQUID_DELIVERY_FORMAT`, `GIANT_SQUID_BUF_SIZE` and
`GIANT_SQUID_DOWNLOAD_RETRY_SECS`. The session is cached in `$HOME/.mwa-asvo/tokens.json`.

You can also run it with `python -m mwa_giant_squid_cli`.

What is particular to running the program from Python:

- Ctrl-C ends the process at once, as it ends the Rust program. The program puts the default action of
  Ctrl-C back when it starts, because Python's handler could not run while the Rust code runs.
- The output goes to the real standard output and standard error of the process, not to `sys.stdout` and
  `sys.stderr`. A program that runs the command in a thread of its own cannot capture it with Python's
  redirects (use a subprocess).
- The log lines are the Rust program's own, on standard error. They are not Python `logging` records.
- The function `mwa_giant_squid._run_cli` and the package `mwa_giant_squid_cli` are not part of the API of
  the module. Do not depend on them. If you want to write your own client in Python, use the module (the rest
  of this guide).

## Authentication

You need an MWA ASVO API key. To get one, log in to the
[MWA ASVO portal](https://asvo.mwatelescope.org/) and copy the key from your profile.

`MwaAsvoClient(config)` logs in when it is created. The `MwaAsvoClientConfig` is the same as the library's: it holds the
host, your API key, the API timeout and the token cache. `MwaAsvoClientConfig` itself reads no environment variable.
To read them as the `giant-squid` command does, use `client_config_from_env()`.

```python
import mwa_giant_squid as gs

# Your program gives the key ...
client = gs.MwaAsvoClient(gs.MwaAsvoClientConfig("https://asvo.mwatelescope.org:443", api_key))

# ... or the environment does: MWA_ASVO_API_KEY (required), MWA_ASVO_HOST, MWA_ASVO_API_TIMEOUT and HOME.
client = gs.MwaAsvoClient(gs.client_config_from_env())
```

`MwaAsvoClientConfig(host, api_key, *, api_timeout=None, token_cache_path=None)` has these values. They are also
attributes, which you can change before you make the client.

| Argument | Meaning |
|---|---|
| `host` | The MWA ASVO URL. Use `http://` only for a local test server. All other hosts must use TLS. |
| `api_key` | Your API key. The `repr` of the config does not show it. |
| `api_timeout` | The time limit for one API request, in seconds (more than 0). `None` uses `DEFAULT_API_TIMEOUT`. |
| `token_cache_path` | A file in which to keep the session between runs. `None` keeps the session in memory only. A session is used only by a client with the same `host` and `api_key` as the one that made it; the file holds a hash of the key, never the key. |

The MWA ASVO allows only a few logins each minute. A program that runs often must set
`token_cache_path`. The `giant-squid` command uses `$HOME/.mwa-asvo/tokens.json`
(`default_token_cache_path(home)`). You can give the same path to share its session (for the same host and API key):

```python
from pathlib import Path

config = gs.MwaAsvoClientConfig(host, api_key, token_cache_path=gs.default_token_cache_path(Path.home()))
client = gs.MwaAsvoClient(config)
```

To use a different MWA ASVO server (for example, to test a new feature), give its URL as `host`.

## List jobs

`get_jobs` gets your jobs, as `giant-squid list` does. It takes a `JobsFilter`, which has lists of Job IDs, Obs IDs,
job types and job states, `days` or `date_from` and `date_to`, `sort_by`, and `limit` (the most jobs to get: the
first ones that match, in the order of `sort_by`; `None` gets them all). The server does what it can (one
state, one type, the days or the dates, the sort order), and the module
filters the rest. Every filter that is `None` does not filter, except `days` and `sort_by`: with `days=None` you
get the jobs from the MWA ASVO's default window (the schema's default for `days`, which is also the most `days`
can be), not your full history. The jobs are selected by `days` or by `date_from` and `date_to`, not by both:
`days` with a date raises `MwaAsvoApiErrorInvalidParameter`, and with a date and no `days` the request has `"days": null`. A job older
than that is not returned, so `download_job` and `MwaAsvoJobVec.all_ready` cannot find it either.

```python
from mwa_giant_squid import JobsFilter, JobState, JobType, SortBy

# The jobs of the past 7 days (days: 1 to 30) that are completed.
jobs = client.get_jobs(JobsFilter(days=7, job_states=[JobState.Completed]))
for job in jobs:
    print(job.job_id, job.obs_id, job.job_type, job.job_state, job.created)

# The 10 newest jobs.
jobs = client.get_jobs(JobsFilter(sort_by=SortBy.Id, limit=10))

# Several Obs IDs, job types and job states.
jobs = client.get_jobs(
    JobsFilter(
        obs_ids=[1065880128, 1065880248],
        job_types=[JobType.Visibility],
        job_states=[JobState.Completed, JobState.Error],
    )
)
```

`get_jobs()` with no filter gets the jobs of the default window. `job_ids` and `obs_ids` cannot be given together:
that raises `MwaAsvoApiErrorInvalidParameter`, as `JobsFilter.validate()` does. Each value of a `JobsFilter` is checked
when you set it, as the Rust type is: an Obs ID that is not valid raises `ObsIdError`, a Job ID of 0 raises
`ParseErrorZeroJobId`, and `days` outside 1 to 30 or `limit` below 1 raises `MwaAsvoApiErrorInvalidParameter`.

`get_job(job_id)` gets one job, of any age: the job list has only the jobs of its window. A Job ID that the MWA ASVO
does not have raises `MwaAsvoErrorNoMwaAsvoJob`.

### Obs IDs

An Obs ID argument takes an `int` or an `ObsId`. `ObsId` is the library's checked Obs ID (`ObsId.MIN`, the MWA ASVO's
minimum 1056643216, to `ObsId.MAX`). An `int` that is not a valid Obs ID raises `ObsIdError`. The `parse_*`
functions read a number with 10 digits as an Obs ID, so a 10-digit number below `ObsId.MIN` raises
`ParseErrorInvalidObsId`, not a Job ID. `MwaAsvoJob.obs_id`, `CsvJobFailure.obs_id` and the `obs_id` of an error are
`ObsId`. An `ObsId` is not an `int`, but it acts as one where a number is needed: it is equal to the `int` of the
same value, has its hash, is ordered with it, and has `__int__` and `__index__`. `json.dumps` does not know it:
use `int(obs_id)`.

```python
from mwa_giant_squid import ObsId, ObsIdError

obs_id = ObsId(1065880128)  # or ObsId.from_str("1065880128")
assert obs_id == 1065880128
print(int(obs_id), ObsId.MIN, ObsId.MAX)

try:
    ObsId(123)
except ObsIdError as e:
    print(e.kind, e.value)  # WrongNumDigits 123
```

The functions that read IDs on the command line are also in the module: `parse_obs_ids_only`,
`parse_job_ids_only`, `parse_many_job_ids_or_obs_ids` and `parse_job_ids_and_obs_ids_from_file` (each argument is an
ID or the name of a file of IDs), and `parse_utc_time` (RFC 3339 or a date, as a `datetime` in UTC). A problem is a
`ParseError`. `parse_ids_from_text(text)` reads the IDs of a text as `giant-squid download -` reads its standard
input: the output of `giant-squid list --ids` or `list --json`, or IDs that spaces or lines separate. It returns the
Job IDs and the Obs IDs, each ID once, and raises `ParseErrorStdinFailure` (with the `message`) for the error line of
a command that failed.

The result is an `MwaAsvoJobVec`. It supports `len()`, indexing and iteration. Its `filter` method
filters a list that you already have, without a request. Its `json()` method gives the jobs as JSON, an object
keyed by Job ID, as `giant-squid list --json` prints.

`MwaAsvoJob.detail()` is the job as the API gives it, a `JobDetailResponse` that has the attributes of the job. Its
`obs_id` is the `int` that the API gave, not a checked `ObsId`. `JobType.names()` and `JobState.names()` are the
names of the API's values, and `JobType.parse_name(text)` and `JobState.parse_name(text)` read a name as a user types
it (case, spaces, hyphens and underscores do not matter), or raise `MwaAsvoError`.

Notes:

- `JobState` is the MWA ASVO API's job state. `str()` of a member is the API's value, for example
  `completed`. A job is ready for download when it is `Completed`. For an `Error` job, the message is in
  `MwaAsvoJob.error_text`, and the server's error code (an integer, or `None`) is in `MwaAsvoJob.error_code`. The
  MWA ASVO does not document the codes. `MwaAsvoJobVec.all_ready` raises `MwaAsvoError` of kind `JobFailed` for a
  failed job; its message includes the code, for example `has an error (code 7): the conversion failed`, and
  the exception has the attribute `error_code`.
- The download links of a completed job work for 7 days, and the job stays `Completed` in the API. `MwaAsvoJob.expires` is when its links stop working (the `Expires` of its Acacia URLs, or `None`), `MwaAsvoJob.is_expired` is whether they have, and `MwaAsvoJob.display_state` is the state as `giant-squid list` shows it (`completed (ready)` or `completed (expired)` for a completed job). A download of an expired job, and `MwaAsvoJobVec.all_ready` for one, raise `MwaAsvoError` of kind `JobExpired`, with `job_id` and `expired`: resubmit the job.
- Times (`created`, `started`, `completed`, `modified`) are `datetime.datetime` objects with a time zone.
  The `date_from` and `date_to` arguments must have a time zone too, or the call raises `TypeError`.
- The files of a ready job are in `job.product.files` (a `JobProduct`). Each `JobFile` has `type` (a
  `DeliveryDestination`: `Acacia`, `Scratch` or `Dug`), `url`, `path`, `size`, `sha1` and `format`.
  `MwaAsvoJob.total_size` is the sum of the `size_bytes` of the files (the size that `giant-squid list` shows), or
  `None` for a job with no product yet.
- `MwaAsvoJob.download_destination(download_dir, job_subdirectory=True)` is the directory that a download of the job
  to `download_dir` puts its files in: `download_dir/<job_id>`, or `download_dir` with `job_subdirectory=False`. A
  Scratch job is always `download_dir`: its folder is moved into it. It makes no directory.

## Submit jobs

There are three submit methods, one for each MWA ASVO submit endpoint, and each takes a request body class:

| Method | Request body | `giant-squid` command |
|---|---|---|
| `submit_download_job(params)` | `DownloadJobParams(obs_id, ...)` | `submit-download` |
| `submit_preprocess_job(params)` | `ConversionJobParams(obs_id, ...)` | `submit-preprocess` |
| `submit_preprocess_job(params)` | `ImagingJobParams(obs_id, output_mode=..., ...)` | `submit-image` |
| `submit_image_from_job(params)` | `ImageFromJobParams(source_job_id, output_mode=..., ...)` | `submit-image-from-job` (no Obs ID: the MWA ASVO takes it from the job) |
| `cancel_job(job_id)` | | `cancel` |

A `DownloadJobParams` is the body of every download job: raw visibilities, metadata, voltages or beamformer files. The
MWA ASVO finds the kind of data from the observation. `only_metadata=True` asks for the metadata only, and `offset`,
`duration`, `from_channel` and `to_channel` are for a voltage observation: the MWA ASVO refuses them for an observation
that has no voltages, and with `only_metadata=True`. `only_metadata`, `image_size` and `pixel_scale` default to `None`: the MWA ASVO API gives them no
default, so the body leaves them out (the MWA ASVO calculates the image size and the pixel scale). `output_mode` of the
imaging classes is a required keyword argument, because the API gives it no default. The polarisation is
`polarization` (the API's name). The imaging classes have no `clean_threshold` and no `nwlayers`, which the MWA ASVO
API no longer has: use `abs_threshold` and `wstack_nwlayers`.

Every keyword argument of a class has the MWA ASVO's default as its default value. The type stub
(`mwa_giant_squid.pyi`) shows it, for example `avg_freq_res: float | None = 40.0`, and so does `help()`. In
`help()` (and `inspect.signature`) an enum default is written as a quoted name, for example
`delivery='DeliveryDestination.Acacia'`, because Python accepts only literals there; the default is the enum member
`DeliveryDestination.Acacia`. Leave an argument out to use the default.

`None` is not the default. An argument that the MWA ASVO allows to be `null` (its type in the stub has `| None`)
accepts `None`, and `None` is sent as `null`. For example, `avg_freq_res=None` sends `"avg_freq_res": null`. The
MWA ASVO schema does not say what the MWA ASVO does with a `null` for each argument.

The keyword names are the MWA ASVO API field names, for example `avg_freq_res`. Where an argument has a
fixed set of values, the module has an enum (`DeliveryDestination`, `DeliveryFormat`, `OutputFormat`, `PhaseCentre`,
`ImageOutputMode`, `Polarization`, `ImageWeighting`, and `JobState`, `JobType` and `SortBy` for job lists). The
docstring of each class gives the limits of each number.

Each class is a plain class. Every argument is an attribute that can be read and changed, and the object can be
submitted again after a change. Only the values whose Rust type cannot hold a wrong one are checked when they are set:
an Obs ID is an `ObsId` (`obs_id` returns an `ObsId`, and a number that is not valid raises `ObsIdError` when the class
is made or `obs_id` is set), and `source_job_id` is not 0 (`ParseErrorZeroJobId`, as for every Job ID). The limits of the other values are checked by
`validate()` and when the job is submitted.

The library's functions that make a body are in the module with the same names: `download_params(obs_id)`,
`conversion_params(obs_id)`, `imaging_params(obs_id, output_mode)` and `image_from_job_params(source_job_id, output_mode)`. Each gives the class
for the body that the library makes, which has the MWA ASVO's defaults (`download_params(obs_id)` is
`DownloadJobParams(obs_id)`).

```python
from mwa_giant_squid import ConversionJobParams, DeliveryDestination, DeliveryFormat, OutputFormat

params = ConversionJobParams(
    1065880128,
    output=OutputFormat.Ms,
    avg_freq_res=80.0,
    delivery=DeliveryDestination.Acacia,
    delivery_format=DeliveryFormat.Tar,
)
params.avg_time_res = 4.0
reply = client.submit_preprocess_job(params)
print(reply.job_id, reply.status, reply.message)
```

`validate()` of a class checks the values against the limits with the library's `validate_*_params` function, and
raises `MwaAsvoApiErrorInvalidParameter` for the first value that is outside them (`name` is the argument, `message` says
what is wrong). The submit methods do this before they send a request,
so nothing is sent for a body with a value outside the limits of the schema. The rules that are not in the schema (for
example, Acacia delivers a tar only, so it does not take `delivery_format=DeliveryFormat.Files`) are the MWA ASVO's: it
refuses such a body with a validation error.

`submit_download_job` takes a `DownloadJobParams`, the one class for every download body.
`submit_preprocess_job` takes a `PreprocessJobParams`, the library's enum of the two preprocess bodies:
`PreprocessJobParams.Conversion(params)` or `PreprocessJobParams.Imaging(params)`. It also takes one of the two
classes alone, as the same variant. The enum has `validate()`, and the variants can be used with `match`. A
`TypeError` is raised for an object that is none of these.

Each submit method returns a `JobSubmittedResponse` with `job_id`, `message` and `status`. The `status`
(a `Status`: `Success` or `Failed`) and the `message` describe the reply and are for display. A call that fails
raises an exception, so do not use `status` to decide whether a call worked.

`cancel_job` returns a `JobCancelledResponse`, which has the same attributes. The MWA ASVO answers the cancellation of a job that is already cancelled
with a normal reply, not an error, so no exception is raised. The reason is in `message`. Any other refusal
is an error and raises `MwaAsvoApiError`.

### Submit one job for each of several Obs IDs

`submit_many(obs_ids, params)` submits one job for each Obs ID, in their order, as the `giant-squid submit-*`
commands do. Each job has the request body `params` (a `DownloadJobParams`, or a `PreprocessJobParams`,
`ConversionJobParams` or `ImagingJobParams`) with the Obs ID of the job; the `obs_id` of `params` is not used. A
submission that fails does not stop the others. The method returns a `SubmitResult` for each Obs ID: its `obs_id`,
and the `response` (a `JobSubmittedResponse`), or the `error` (an `MwaAsvoApiError`) of a submission that failed. A
body with a value outside the limits of the schema is not sent: its `error` is `MwaAsvoApiErrorInvalidParameter`.

```python
params = gs.ConversionJobParams(1065880128, avg_freq_res=80.0)
for result in client.submit_many([1065880128, 1065880136], params):
    if result.error is not None:
        print(result.obs_id, result.error)
    else:
        print(result.obs_id, result.response.job_id)
```

### Submit the jobs of a manta-ray-client CSV file

`submit_csv_file` submits the jobs of a [manta-ray-client](https://github.com/MWATelescope/manta-ray-client) CSV
file (the file that `mwa_client -c` reads). Each line of the file is one job. It is the same method as
`MwaAsvoClient::submit_csv_file` of the Rust library, and the file format is the one that
[the README](https://github.com/MWATelescope/giant-squid#jobs-from-a-manta-ray-client-csv-file) describes.

```python
replies = client.submit_csv_file("jobs.csv")  # a str or a path
for reply in replies:
    print(reply.job_id, reply.message)
```

The whole file is read and checked before anything is submitted. Then the jobs are submitted in the order of the
file, and the list has the `JobSubmittedResponse` of each. A key that a line does not give has the default of the
MWA ASVO. A `CsvDefaults` gives the `delivery`, `delivery_format` and `allow_resubmit` of the lines that do not give
that key. `submit_csv_file` reads no environment variable, so `GIANT_SQUID_DELIVERY` is not used, unless you call
`CsvDefaults.from_env()`:

```python
from mwa_giant_squid import CsvDefaults, DeliveryDestination

defaults = CsvDefaults(delivery=DeliveryDestination.Scratch, allow_resubmit=True)
replies = client.submit_csv_file("jobs.csv", defaults)  # or CsvDefaults.from_env()
```

A key that a line gives twice, and a line that makes the same job as an earlier line, are logged as warnings (see
[Logging](#logging)).

If the file has a problem, the call raises an exception and submits nothing:

- `OSError` (for example `FileNotFoundError`): the file cannot be read.
- `CsvSubmitErrorNoJobs` (kind `NoJobs`, with `path`): the file has no job (it is empty, or has only blank lines and
  comments).
- `CsvSubmitErrorInvalid` (kind `Invalid`, with `errors`): a line has a problem, for example a key that the job type
  does not have, or a value outside the limits of the MWA ASVO. `errors` has a `CsvRowError` (`line` and `message`)
  for every bad line, and the message lists them.

A job that fails does not stop the others. When any job fails, the call raises `CsvSubmitErrorFailed` (kind `Failed`)
after it has tried every job. The jobs that did not fail were submitted: the exception has their replies, so you do
not submit them again. All three are instances of `CsvSubmitError`.

```python
from mwa_giant_squid import CsvSubmitErrorFailed

try:
    replies = client.submit_csv_file("jobs.csv", defaults)
except CsvSubmitErrorFailed as e:
    for reply in e.submitted:  # the jobs that were submitted, in the order of the file
        print("submitted", reply.job_id)
    for failure in e.failures:  # the jobs that were not
        print("line", failure.line, "Obs ID", failure.obs_id, "failed:", failure.error)
```

Each `CsvJobFailure` has `line` (of the file), `obs_id` and `error`, the `MwaAsvoApiError` of the request.

#### The steps of `submit_csv_file`

`submit_csv_file` is `read_manta_ray_csv` and `submit_csv_jobs`, as in the Rust library. You can do the steps
yourself, for example to show the jobs before they are submitted, or to report each job as soon as it is done:

```python
from mwa_giant_squid import CsvJobsFailed, read_manta_ray_csv

jobs = read_manta_ray_csv("jobs.csv", defaults)  # a list of CsvJob, checked
for job in jobs:
    print(job.line, job.obs_id, job.params.description())  # for example "visibility download"


def report(job, result):
    # `result` is the JobSubmittedResponse, or the MwaAsvoApiError of a request that failed (given, not raised).
    print(job.line, result)


try:
    replies = client.submit_csv_jobs(jobs, report)
except CsvJobsFailed as e:
    print(len(e.submitted), "submitted,", len(e.failures), "failed")
```

`parse_manta_ray_csv(text, defaults=None)` reads the text of a file, and raises `CsvError` (with `errors`) for the bad
lines. `read_manta_ray_csv(path, defaults=None)` reads a file, and raises `CsvFileErrorInvalid`,
`CsvFileErrorNoJobs` or `OSError`. A `CsvJob` has `line`, `obs_id` and `params`, a `CsvJobParams`:
`CsvJobParams.Conversion`, `Imaging`, `Download`, `Voltage` or `Beamformer`, each of which holds the request body
(`params`), the class that the matching submit method takes (a `DownloadJobParams` for each of the download jobs: the
variant keeps the job type of the line).
`CsvJobParams.description()` and `validate()` are the library's. `client.submit_csv_job(job.params)` submits one job.
If the function that you give `submit_csv_jobs` raises, the other jobs are still submitted (the library's loop cannot
be stopped), it is not called again, and its first exception is raised when the jobs are done.

## Wait for jobs

`wait_for_jobs` waits as `giant-squid wait` does: it gets the job list until every job is ready, and returns the
last job list. It logs the state of each job when it changes. `initial_delay`, `poll_interval` and `retry_duration`
are in seconds (defaults `DEFAULT_WAIT_INITIAL_DELAY`, `DEFAULT_WAIT_POLL_INTERVAL` and
`DEFAULT_WAIT_RETRY_DURATION`). Ctrl-C stops it with `KeyboardInterrupt`.

```python
jobs = client.wait_for_jobs([reply.job_id])
```

It raises `MwaAsvoError` if a job is missing, has an error, was cancelled, or is completed but its download links
have expired (kind `JobExpired`). To check a job list that you already have, without a request,
`MwaAsvoJobVec.all_ready` returns `False` while a job is in progress, and raises as `wait_for_jobs` does.

## Download

`download_job(job_id, options)` downloads the files of one ready job. `download_obs(obs_id, options)` does the same
for the one ready job of an Obs ID. Both return the `MwaAsvoJob` that was downloaded, so `download_obs` gives the
Job ID of the Obs ID's job. `options` is a `DownloadOptions`.

```python
client.download_job(reply.job_id, gs.DownloadOptions("/data/mwa"))
```

`download_job` gets the job by its Job ID, and `download_obs` gets the job list first. To download several jobs,
use `download_many(options, job_ids=..., obs_ids=..., concurrency=None)`, as `giant-squid download` does. It gets the
job list once, downloads a job that is given twice (also by its Job ID and its Obs ID) once, runs `concurrency`
downloads at a time (`None` is `DEFAULT_CONCURRENT_DOWNLOADS`), and returns a `DownloadResult` for each download: its
`job_id` or `obs_id`, and its `job`, or the `error` (an `MwaAsvoError`) of a download that failed. One failure does
not stop the others. The progress callback of `options` gets the events of every download.

```python
for result in client.download_many(gs.DownloadOptions("/data/mwa"), job_ids=[123, 124]):
    if result.error is not None:
        print(result.job_id, result.error)
```

To find jobs in a job list that you have, without a request, use `download_job_from(jobs, job_id, options)` or
`download_obs_from(jobs, obs_id, options)`.

The directory must exist. The call blocks until the download ends. It releases the GIL, so other Python
threads run during the download. One `DownloadOptions` can serve a series of downloads: set `download_number`
between them. `DownloadSettings.from_env()` reads `GIANT_SQUID_BUF_SIZE` and `GIANT_SQUID_DOWNLOAD_RETRY_SECS`, as the
command does. Give its `buffer_size` and `retry_duration` to the options.

`DownloadOptions(download_dir, *, keep_tar=False, job_subdirectory=True, no_resume=False, hash=True,
progress=None, buffer_size=None, retry_duration=None, download_number=1, download_count=1)`. Each is also an
attribute.

| Argument | Meaning |
|---|---|
| `keep_tar` | Keep the tar file. By default the module unpacks it while it downloads. |
| `job_subdirectory` | Put the files in a directory of their own, `download_dir/<job_id>`, which is made if it is not there. Default: `True`, as for the `giant-squid` command. `False` puts the files in `download_dir` itself, as giant-squid 2.x did (use it for a partial download that an earlier version left there). It has no effect on a Scratch job, which is moved into `download_dir` in a folder of its own. |
| `no_resume` | Download the whole file again, even if part of it is on disk. |
| `hash` | Check the SHA-1 hash of the file. A resumed download, and a complete file that is already on disk, are always checked. Default: `True`. |
| `progress` | A function that receives `DownloadProgress` events. |
| `download_dir` | The directory for the files. It must exist. |
| `buffer_size` | How many bytes to hold in memory before they are written. Default: `DEFAULT_DOWNLOAD_BUFFER_SIZE`. At least `MIN_DOWNLOAD_BUFFER_SIZE`. |
| `retry_duration` | How long to retry a failing download, in seconds. `0` disables retries. Default: `DEFAULT_DOWNLOAD_RETRY_DURATION`. |
| `download_number`, `download_count` | The place of this download in a series. They set the `[1/2]` text in labels. |

### Resume and Ctrl-C

A partial file stays on disk. A new call resumes it. When you press Ctrl-C in the main thread, the
download stops at the next chunk (or at once, while it waits to retry) and the call raises
`KeyboardInterrupt`. This also holds when the signal arrives while the module is writing a log record: the
module takes the `KeyboardInterrupt` that the logging call raised and stops the download. In any other thread
Python does not run signal handlers, so a download in a worker thread cannot be stopped by Ctrl-C.

### Progress

The `progress` function receives one of three event classes. They are subclasses of `DownloadProgress`,
so `isinstance` and `match` work:

```python
from mwa_giant_squid import DownloadProgress

total = 0
done = 0


def on_progress(event: DownloadProgress) -> None:
    global total, done
    match event:
        case DownloadProgress.Started(total_bytes=total_bytes, position=position):
            total, done = total_bytes, position  # a second Started for a file means a restart
        case DownloadProgress.Advanced(bytes=n):
            done += n
            print(f"{done / total:.0%}", end="\r")
        case DownloadProgress.Finished():
            print()


client.download_job(job_id, gs.DownloadOptions("/data/mwa", progress=on_progress))
```

`Advanced` events are combined, so the function is called about 10 times each second at most. If
the function raises an exception, the download stops and the call raises that exception.

## Errors

| Exception | When |
|---|---|
| `MwaAsvoApiError` | An API call failed, or an argument is outside what the MWA ASVO API allows. It has a subclass for each Rust variant: `MwaAsvoApiErrorMissingAuthKey`, `MwaAsvoApiErrorAuthenticationFailed`, `MwaAsvoApiErrorConversion`, `MwaAsvoApiErrorInvalidParameter` (an argument is outside the limits; `name` and `message`), `MwaAsvoApiErrorBadJson`, `MwaAsvoApiErrorHttp`, `MwaAsvoApiErrorServer` and `MwaAsvoApiErrorBadStatus`. For an error that the server describes, the message is the server's: its error code and message, then its detail, its suggestion, the field errors and the request ID, each on a line of its own. A reply whose error code is not one of the API's error codes (the schema's `ErrorCode`) is a `MwaAsvoApiErrorBadStatus`, with the reply as its message. |
| `MwaAsvoError` | A job check or download failed: the job is missing or not ready, a transfer failed, or a hash does not match. It has a subclass for each Rust variant (`MwaAsvoErrorNoMwaAsvoJob`, `MwaAsvoErrorNotReady`, `MwaAsvoErrorHashMismatch`, `MwaAsvoErrorInvalidOption` and so on). `MwaAsvoErrorApi` is an API call that failed inside a check or download, as in the library: for example the login of `MwaAsvoClient(config)`, or the job list that a download gets first. Its `source` is the `MwaAsvoApiError`, which is also its `__cause__`. (A file that cannot be read or written is an `OSError`, not this.) |
| `ObsIdError` | A number or text is not a valid Obs ID. `ObsIdErrorWrongNumDigits` and `ObsIdErrorParse` are the subclasses for its two kinds. |
| `ParseError` | `parse_obs_ids_only` and the other `parse_*` functions could not read IDs or a time. It has a subclass for each kind (`ParseErrorNoObsIds`, `ParseErrorJobIdsGiven`, `ParseErrorInvalidTime` and so on). A Job ID of 0, in any argument, is a `ParseErrorZeroJobId`, as in the library. A file that cannot be read is an `OSError`. |
| `ValueError`, `TypeError`, `OverflowError` | An argument is not valid as a Python value: a number that is not an integer or is out of range, a negative duration. The module raises these before it sends a request. A value that the MWA ASVO does not allow is an `MwaAsvoApiErrorInvalidParameter` or an `MwaAsvoErrorInvalidOption`, not these. |
| `OSError` | A file or directory cannot be read, written or made: a CSV file, or a file or directory of a download. Python gives the subclass (`FileNotFoundError`, `PermissionError`, `NotADirectoryError` and so on), with the operating system's error number, and the file name when the module knows it. |
| `CsvSubmitError` | `submit_csv_file` did not submit every job of a file. `CsvSubmitErrorInvalid` (a line has a problem; `errors`) and `CsvSubmitErrorNoJobs` (`path`) submit nothing. `CsvSubmitErrorFailed` means that some jobs failed and the others were submitted: it has `submitted` (the replies) and `failures` (a `CsvJobFailure` for each job that was not). |
| `CsvFileError`, `CsvError` | `read_manta_ray_csv` (`CsvFileErrorInvalid` with `errors`, `CsvFileErrorNoJobs` with `path`) or `parse_manta_ray_csv` (`CsvError` with `errors`) could not read the jobs of a file. |
| `CsvJobsFailed` | `submit_csv_jobs` submitted the jobs, and some failed. It has `submitted` and `failures`. |
| `KeyboardInterrupt` | Ctrl-C stopped a download. |

Each of `MwaAsvoApiError`, `MwaAsvoError`, `ObsIdError`, `ParseError`, `CsvSubmitError` and `CsvFileError` has a
subclass for each Rust variant, named by the error and the variant (`MwaAsvoApiErrorServer`). To handle one kind,
catch its subclass. The other attributes exist only for the kinds that use them (see the docstrings). For example:

```python
from mwa_giant_squid import MwaAsvoApiErrorServer

try:
    client.cancel_job(1)
except MwaAsvoApiErrorServer as e:
    print(e.error_code, e.message, e.field_errors, e.request_id)
```

These exceptions also have a `kind` attribute: the name of the Rust variant (`"Server"`). The stubs type it as a
`typing.Literal` of the kinds, and each subclass narrows it to its one kind. A type checker can then check a `match` on
`kind` for missing kinds, and mypy (`--strict-equality`) and pyright (strict mode) report a comparison with a kind
that does not exist.

## Logging

The module sends its log records to the Python `logging` module. The logger names start with
`mwa_giant_squid`. Records below `DEBUG` are not sent, because they can contain tokens.

The module connects to `logging` when you make the first `MwaAsvoClient`, not when you import it. A Rust program can have only one log destination per
process, and the `giant-squid` command needs its own. A log record that something else makes before that point
is not sent anywhere. If another extension module has already set the Rust log destination in the process, the
records go there and `reset_logging()` does nothing.

```python
import logging

logging.basicConfig(level=logging.INFO)
logging.getLogger("mwa_giant_squid").setLevel(logging.DEBUG)
mwa_giant_squid.reset_logging()
```

For speed, the module remembers each logger and its level the first time it logs. If you change the
logging configuration after that, call `reset_logging()`.

A log handler that you add runs inside the module's calls, in the thread that made the call, so keep it fast.
A handler that raises a `KeyboardInterrupt` or `SystemExit` stops a download, like Ctrl-C. Any other exception
from a handler is cleared by the module, and does not break a download.

The `giant-squid` command does not use `logging`: it writes its own log lines to standard error.

## Threads

One `MwaAsvoClient` can be shared by several threads. If the server rejects the session, only one thread
logs in again. The other threads use its new session.

## Limits

- There is no `async` API. Use `asyncio.to_thread` or a thread pool to run calls in the background.
- There are no wheels for free-threaded Python and no wheels for Windows.
