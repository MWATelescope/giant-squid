# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at http://mozilla.org/MPL/2.0/.

"""Download the files of a ready MWA ASVO job with the mwa_giant_squid module. The Rust twin is `download.rs`.

```text
MWA_ASVO_API_KEY=<your key> python examples/download.py
```

Set ``MWA_ASVO_API_KEY`` in the environment (the key is a secret, so it is not a constant). Set
``MWA_ASVO_HOST`` to use a server other than the production MWA ASVO, for example
``https://test-asvo.mwatelescope.org``. If ``HOME`` is set, the session is cached in the token file that
giant-squid and mwa-cli share.
"""

import os
from pathlib import Path

import mwa_giant_squid as gs

# The job to download. It must be ready.
JOB_ID = 1
# The directory to download to. It must exist. The files go in DOWNLOAD_DIR/<JOB_ID>.
DOWNLOAD_DIR = Path(".")


def make_client() -> gs.MwaAsvoClient:
    """Make a client from the environment.

    The module reads no environment variables, so this program (the caller) reads them. If ``HOME`` is set, the
    session is cached in the token file that giant-squid and mwa-cli share.
    """
    api_key = os.environ.get(gs.ENV_MWA_ASVO_API_KEY)
    if api_key is None:
        raise SystemExit(f"Error: {gs.ENV_MWA_ASVO_API_KEY} is not set")
    host = os.environ.get(gs.ENV_MWA_ASVO_HOST, gs.DEFAULT_MWA_ASVO_HOST)
    home = os.environ.get(gs.ENV_HOME)
    token_cache_path = gs.default_token_cache_path(home) if home is not None else None
    return gs.MwaAsvoClient(gs.MwaAsvoClientConfig(host, api_key, token_cache_path=token_cache_path))


def progress(event: gs.DownloadProgress) -> None:
    """Print the start and the end of the download of each file."""
    match event:
        case gs.DownloadProgress.Started(label=label, total_bytes=total_bytes):
            print(f"{label} {total_bytes} bytes")
        case gs.DownloadProgress.Finished():
            print("Finished.")
        case _:
            pass


def main() -> None:
    """Download the job, and say where its files are."""
    client = make_client()

    # `DownloadOptions` has the defaults of the `giant-squid` command.
    options = gs.DownloadOptions(DOWNLOAD_DIR, progress=progress)
    job = client.download_job(JOB_ID, options)

    destination = job.download_destination(DOWNLOAD_DIR, options.job_subdirectory)
    print(f"Downloaded Job ID {job.job_id} to {destination}")


if __name__ == "__main__":
    main()
