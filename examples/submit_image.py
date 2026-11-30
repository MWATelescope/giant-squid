# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at http://mozilla.org/MPL/2.0/.

"""Submit an imaging job for one observation (the FITS images are its output), with the mwa_giant_squid module.
The Rust twin is `submit_image.rs`.

```text
MWA_ASVO_API_KEY=<your key> python examples/submit_image.py
```

Set ``MWA_ASVO_API_KEY`` in the environment (the key is a secret, so it is not a constant). Set
``MWA_ASVO_HOST`` to use a server other than the production MWA ASVO, for example
``https://test-asvo.mwatelescope.org``. If ``HOME`` is set, the session is cached in the token file that
giant-squid and mwa-cli share.
"""

import os

import mwa_giant_squid as gs

# The observation to submit the job for.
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
    """Submit the job, and print its Job ID. The job has the defaults of the MWA ASVO."""
    client = make_client()

    params = gs.PreprocessJobParams.Imaging(gs.imaging_params(OBS_ID, gs.ImageOutputMode.Fits))
    reply = client.submit_preprocess_job(params)

    print(f"Submitted Job ID {reply.job_id}: {reply.message}")


if __name__ == "__main__":
    main()
