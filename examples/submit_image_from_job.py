# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at http://mozilla.org/MPL/2.0/.

"""Submit an imaging job from a conversion job with the mwa_giant_squid module. The Rust twin is
`submit_image_from_job.rs`.

The program submits a conversion job, waits until it is ready, then submits an imaging job from it, with the FITS
images as its output.

```text
MWA_ASVO_API_KEY=<your key> python examples/submit_image_from_job.py
```

Set ``MWA_ASVO_API_KEY`` in the environment (the key is a secret, so it is not a constant). Set
``MWA_ASVO_HOST`` to use a server other than the production MWA ASVO, for example
``https://test-asvo.mwatelescope.org``. If ``HOME`` is set, the session is cached in the token file that
giant-squid and mwa-cli share.
"""

import os

import mwa_giant_squid as gs

# The observation to make the conversion job for.
OBS_ID = 1_065_880_128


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


def main() -> None:
    """Submit a conversion job, wait for it, then submit an imaging job from it."""
    client = make_client()

    # The conversion job, with the defaults of the MWA ASVO.
    params = gs.PreprocessJobParams.Conversion(gs.conversion_params(OBS_ID))
    conversion = client.submit_preprocess_job(params)
    print(f"Submitted conversion Job ID {conversion.job_id}: {conversion.message}")

    # This can take a long time. It fails if the job has an error or is cancelled.
    print(f"Waiting for conversion Job ID {conversion.job_id}...")
    client.wait_for_jobs([conversion.job_id])

    # The imaging job from the conversion job. The MWA ASVO takes the Obs ID from it.
    imaging = client.submit_image_from_job(gs.image_from_job_params(conversion.job_id, gs.ImageOutputMode.Fits))
    print(f"Submitted imaging Job ID {imaging.job_id}: {imaging.message}")


if __name__ == "__main__":
    main()
