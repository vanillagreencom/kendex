- github-repository-settings now owns review-file rendering and GitHub settings reporting. Trusted verification checks the selected installed owner's rendered review files using the project's configured output mode.

  You do: Replace your `[skills.bot-instructions]` declaration with `[skills.github-repository-settings]` (remove the old declaration if the new one is present), and set `GITHUB_STANDARD_BOT_REVIEW = "on"` under `[env]` in `kendex.settings.toml` if you have no mode set.
