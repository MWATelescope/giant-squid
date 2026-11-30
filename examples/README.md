# Examples

Each example is a stand-alone script in Rust (`.rs`) and in Python (`.py`). The two do the same steps.
Set the constants at the top of a script (for example `OBS_ID`) before you run it.

| Example | What it does |
|---|---|
| `list_jobs` | Lists your jobs from the past `DAYS` days, and counts the ready ones. |
| `submit_download` | Submits a download job (visibility, metadata, voltage or beamformer) for `OBS_ID`. |
| `submit_preprocess` | Submits a conversion job for `OBS_ID`. |
| `submit_image` | Submits an imaging job for `OBS_ID`. The output is the FITS images. |
| `submit_image_from_job` | Submits a conversion job for `OBS_ID`, waits until it is ready, then submits an imaging job from it. |
| `download` | Downloads the files of the ready job `JOB_ID` to `DOWNLOAD_DIR/<JOB_ID>`. |

## Environment

- `MWA_ASVO_API_KEY` (required): your API key. It is not a constant, so it does not go into source control.
- `MWA_ASVO_HOST` (optional): a server other than the production MWA ASVO, for example
  `https://test-asvo.mwatelescope.org`.
- `HOME` (optional): if it is set, the session is cached in the token file that giant-squid and mwa-cli share.

The library and the module read no environment variables. Each script reads them itself.

## Run

Rust (add `--no-default-features` to build without the `bin` feature):

```bash
MWA_ASVO_API_KEY=<your key> cargo run --example list_jobs
```

Python (install the `mwa-giant-squid` package first, see [docs/PYTHON.md](../docs/PYTHON.md)):

```bash
MWA_ASVO_API_KEY=<your key> python examples/list_jobs.py
```

A submit example creates a job on the MWA ASVO, and `download` writes files to disk. Check the constants first.
