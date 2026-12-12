# Google Antigravity

Enable Antigravity on each worker that can run the Google CLI. Install the Linux
CLI on a local worker or use an image containing it on a container worker.
Set `executable` to the absolute path printed by `command -v agy` if the
installer placed it outside the worker's PATH. Google added ACP in CLI 1.5.0.
[Google's CLI releases](https://antigravity.google/releases?tab=cli)

```toml
[harness.antigravity]
enabled = true
executable = "agy"
```

In Settings, add a **Gemini API** provider, save its API key under **AI Credentials**,
and create an account that grants access to the desired profile. Allow **Antigravity**
in the profile. Choose that profile, agent and account in the conversation composer.
The worker injects the account's key as `GEMINI_API_KEY` into the session process.
When Google requests authentication, the worker selects the ACP
`gemini-api-key` method and retries the session. Google browser sign-in belongs
to the interactive CLI. Mochiba sessions use their own private home.
[Google's ACP authentication guide](https://antigravity.google/docs/ide/extensions/acp/#authentication)

To check a worker installation or run a standalone turn, use the same config
file for both commands. Export `GEMINI_API_KEY` in the calling shell for the turn.

```sh
gatehouse orchestrator --config worker.toml probe antigravity
gatehouse orchestrator --config worker.toml run antigravity --workspace "$PWD" \
  --credential-env GEMINI_API_KEY --interactive --prompt 'Summarize the workspace'
```

Standalone Antigravity runs ask before approving a tool by default. In the
workbench, choose **Plan mode** before launch or between turns. The worker checks
that the CLI offers both `plan` and `default` and waits for Google to confirm the
change. Leaving Plan mode restores `default` and keeps the session's approval policy.

Antigravity streams text, thoughts, tool status and plans over stdio. The model
picker uses the account's advertised ACP session catalog. Image prompts and
native session restoration depend on capabilities advertised by the installed CLI.
On the same worker, ACP can resume a provider session from its session ID, agent
home and workspace. On a fresh worker, Mochiba restores workspace files from
the portable checkpoint and supplies conversation history from the gateway to a
new provider session. The private `.gemini` directory stays on the original worker.

The worker requests terminal sandboxing and disables telemetry. On-request mode
forwards tool decisions to the conversation. Denying a tool, cancelling a turn
or closing a pending request never grants persistent permission. Full Access
requires an explicit profile grant. Mochiba does not advertise host-managed
filesystem or terminal capabilities to the CLI.

## Container image

Download the archive matching the worker architecture and place it under the name
`agy.tar.gz` in an otherwise empty directory. Obtain its SHA-512 from Google's
release manifest. Build with a digest-pinned Linux base providing `tar`,
`sha512sum`, `groupadd`, and `useradd`.

```sh
just image-build-antigravity "$BASE_IMAGE" "$ARCHIVE_DIR" "$AGY_SHA512" "$IMAGE"
```

Publish the resulting image and use its digest in `harness.antigravity.image`.
The recipe verifies the archive and exercises the installed executable's ACP
entry point. [Google ACP documentation](https://antigravity.google/docs/ide/extensions/acp/).
