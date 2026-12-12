# mochiba-deployer-aws

Thin zero-SDK AWS EC2 SigV4 REST provisioner for on-demand Gatehouse orchestrators (`Backend` implementation for `AwsEc2Deployer` and `AwsEc2DeployConfig`). Called by `mochiba-workers`.

## Responsibilities

- Signs EC2 Query API (`Version=2016-11-15`) `POST /` requests directly with `AWS4-HMAC-SHA256` (`ring` + `sha2`) over strict HTTPS (`reqwest`, no redirects, no proxy, optional strict `ca_file` pinning with built-in roots disabled).
- Reloads the private `0600` `credentials_file` (JSON or env format, opened with `O_NOFOLLOW | O_NONBLOCK` and checked via `fstat`) per request so STS temporary credentials rotate without restarting Gatehouse.
- Enforces cost and isolation guardrails: required deployment `owner_id` (`mochiba:owner`) and `subnet_id` scoping, mandatory `allowed_instance_types`, rolling hourly launch cap (`max_hourly_guard`), template lifetime ceiling (`max_lifetime_seconds`), idempotent `ClientToken`, IMDSv2 with hop limit 1, `InstanceInitiatedShutdownBehavior=terminate`, encrypted `gp3` root volume (`8..=512` GiB, `DeleteOnTermination=true`), zero-secret `cloud-init` bootstrap, ownership + `Name` + canonical `i-` instance ID verification before `TerminateInstances`, and fail-closed paginated orphan listing.

See [on-demand orchestrators](../../docs/WORKER-TEMPLATES.md#aws-ec2).
