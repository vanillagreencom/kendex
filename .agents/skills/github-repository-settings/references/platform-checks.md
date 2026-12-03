# GitHub platform checks

Read before running the read-only GitHub report, migrating its settings from review-gate, or finding which package renders the review files.

1. Set the report keys in the `[env]` table of [kendex.settings.toml](../kendex.settings.toml.example).
2. Run the report from the repository checkout. It needs GitHub CLI authentication and jq.

```bash
.agents/skills/github-repository-settings/scripts/validate-standard.sh
```

`--help` gives each row, what it reads and the GitHub permission it needs.

The organization's own tooling owns GitHub App installation, the review-secret environment and its secrets. In the vanillagreen organization, fleet performs that work. Refresh adoption retains its environment check.

## Settings

The shared settings reader checks process values, the private env file (`.env.local`, or the file `KENDEX_ENV_FILE` names), `.kendex/settings.toml` and `kendex.settings.toml`, in that order. `REVIEW_GATE_SETTINGS_FILE` selects an explicit TOML file in place of the two project files. `/dev/null` uses process values and defaults alone.

| Setting | Value |
| --- | --- |
| `GITHUB_STANDARD_PLATFORM_CHECKS` | `"true"` enables the report |
| `GITHUB_STANDARD_REVIEW_WORKFLOW_REPOSITORY_ID` | The positive numeric GitHub repository ID, as a string, of the repository that publishes the required review workflow |
| `GITHUB_STANDARD_REVIEW_WORKFLOW_PATH` | The workflow file's path in its publishing repository. Defaults to `.github/workflows/request-copilot-review.yml` |
| `GITHUB_STANDARD_CONTEXTS` | Required contexts, separated by semicolons |
| `GITHUB_STANDARD_QUEUE_BYPASS` | Actors the report admits on a queue-only ruleset, as semicolon-separated `TYPE:ID:MODE` entries |
| `GITHUB_STANDARD_CHECKS_BYPASS` | Actors the report admits on a checks-only ruleset, in the same format |
| `GITHUB_STANDARD_LAND_BYPASS` | The landing app, in the same format |

- An absent `GITHUB_STANDARD_PLATFORM_CHECKS`, `"false"` or `""` emits a disabled notice and skips GitHub reads.
- The workflow repository ID is required when the report is enabled.
- Bind each required context in the ruleset to its reporting app.
- An empty bypass list admits no actor.

The organization's own ruleset applies approval, stale-dismissal, thread-resolution, deletion and force-push rules. Each repository owns its required checks and merge queue.

A branch that requires the retired gate context fails the required-contexts row, whatever the contexts setting holds.

## Migration from review-gate

1. Set the opt-in and the workflow repository ID.
2. Update the script path.
3. Rename these keys where configured.

| Previous key | Replacement |
| --- | --- |
| `REVIEW_GATE_STANDARD_CONTEXTS` | `GITHUB_STANDARD_CONTEXTS` |
| `REVIEW_GATE_STANDARD_QUEUE_BYPASS` | `GITHUB_STANDARD_QUEUE_BYPASS` |
| `REVIEW_GATE_STANDARD_CHECKS_BYPASS` | `GITHUB_STANDARD_CHECKS_BYPASS` |
| `REVIEW_GATE_STANDARD_LAND_BYPASS` | `GITHUB_STANDARD_LAND_BYPASS` |

Use the replacement keys with either script path. The old script path warns and forwards. An explicit call to that path supplies the previous enablement and workflow repository defaults when those settings are absent. Setting the opt-in to `"false"` or `""` also disables the legacy path.

review-gate now requires github-repository-settings. In an installation containing only this package, this package owns review-file rendering even when it arrived as a dependency. When an installation retains bot-instructions and this package arrived only as a dependency, bot-instructions stays the owner until this package is set up. See the [repository effects principle](https://github.com/vanillagreencom/kendex/blob/main/docs/architecture/repo-effects.md) for linked worktrees and explicit installs.

| Consumer refresh state | What the run does |
| --- | --- |
| This package is selected and review files are configured | Renders in the committed `GITHUB_STANDARD_BOT_REVIEW` mode. An unset mode follows the [render fallback rules](../schemas/renders.md#local-output) or stops with `refresh-error=bot-instructions-render` if the repository needs a mode. |
| A retained bot-instructions installation is selected and review files are configured | Renders the predecessor's full output. Choose `on` when migrating to this package to keep that output. |
| No `[bot-instructions]` table and no marked review files | Logs `refresh-render=skipped package=bot-instructions cause=unconfigured` and continues, including a dependency-only installation with no mode set. |
| Mode unset, no `[bot-instructions]` table, and marked review files remain | Stops the render with an orphan finding. |

To migrate review files in a consumer refresh, declare `[skills.github-repository-settings]` in the effective manifest and set `GITHUB_STANDARD_BOT_REVIEW` under `[env]` in `kendex.settings.toml` in the same change. Commit the mode while bot-instructions is still installed. Once refresh renders the selected mode, run the installed wrapper's `check` before removing the predecessor. For a new repository, follow the [add-repository workflow](../workflows/add-repository.md).

A setup is recorded only in the clone that ran it. To set this package up:

1. Choose `GITHUB_STANDARD_BOT_REVIEW`.
2. Use Set up on this package's page, or run the `add` or `apply` that brings review-gate with `--allow-repo-effects`.

Where this package arrives only as review-gate's dependency, a scripted `add --commit` or `apply --commit` without that flag, in a checkout where bot-instructions is set up, commits nothing, names the setup and exits 1.

In a linked worktree, or in a repository where neither package is set up, an `add` can commit before the setup prompt. The setup then rewrites the review files after that commit. Commit those changes after the setup.

The old path remains supported until 2.0. Remove the ignored keys `REVIEW_GATE_STANDARD_APP`, `REVIEW_GATE_STANDARD_ENVIRONMENT` and `REVIEW_GATE_STANDARD_SECRETS` without replacing them.
