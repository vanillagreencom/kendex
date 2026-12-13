- Jarvis and Fleet read account policy at each pick, so account renewals take effect for the next worker without restarting tmux or signing in again. A pick that skips an expired account reports its end date and source.

  You do: For each Jarvis or Fleet user who runs account picks, copy that user's effective `AGENT_RUNTIME_ACCOUNT_RETIRE`, `AGENT_RUNTIME_ACCOUNT_EXCLUDE` and `AGENT_RUNTIME_ACCOUNT_ALIASES` assignments into `$XDG_CONFIG_HOME/kendex/account-policy.env` as `NAME=value` lines, using `~/.config/kendex/account-policy.env` when `XDG_CONFIG_HOME` is unset or relative.
