# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at http://mozilla.org/MPL/2.0/.

"""List your MWA ASVO jobs with the mwa_giant_squid module. The Rust twin is `list_jobs.rs`.

```text
MWA_ASVO_API_KEY=<your key> python examples/list_jobs.py
```

Set ``MWA_ASVO_API_KEY`` in the environment (the key is a secret, so it is not a constant). Set
``MWA_ASVO_HOST`` to use a server other than the production MWA ASVO, for example
``https://test-asvo.mwatelescope.org``. If ``HOME`` is set, the session is cached in the token file that
giant-squid and mwa-cli share.
"""

import os

import mwa_giant_squid as gs

# List only the jobs from the past this many days (1 to 30). None is the API's default.
DAYS = 7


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
    """List the jobs, then say how many are ready for download."""
    client = make_client()
    jobs = client.get_jobs(gs.JobsFilter(days=DAYS))

    if len(jobs) == 0:
        print("You have no jobs.")
        return

    print(f"{'Job ID':>10}  {'Obsid':>10}  {'Type':<24}  State")
    for job in jobs:
        print(f"{job.job_id:>10}  {job.obs_id!s:>10}  {job.job_type!s:<24}  {job.job_state}")

    # An example of using the module's filters: only the ready jobs.
    ready = jobs.filter(job_states=[gs.JobState.Completed])
    print(f"{len(ready)} of the jobs are ready for download.")


if __name__ == "__main__":
    main()
