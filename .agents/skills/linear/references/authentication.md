# Authentication

Read when selecting, checking or renewing the credential a Linear command uses, or when a write's attribution matters. The person's credential inputs and setup are in [README.md § Setup](../README.md#setup).

## Credential selection

- Credential precedence is `LINEAR_APP_TOKEN`, then the client pair, then `LINEAR_API_KEY`.
- Without a token, a partial pair refuses instead of changing actors.
- Application values use process environment precedence over project files.
- The personal key keeps its project-file precedence over inherited keys.

`auth-check` reports the selected credential and the application's or user's ID and name, and `{ok: false}` when the mint fails.

## Application token

- With `LINEAR_APP_TOKEN`, the skill sends a Bearer header and never mints, renews or caches the token.
- HTTP 401 reports that the token is expired or revoked.
- A configured client pair does not provide a fallback.

## Explicit mint

- Run `linear.sh auth-mint` from a checkout with the client pair to request the default scope.
- Use `linear.sh auth-mint --read-and-comment` with a dedicated application that always requests exactly `read,comments:create`. Changing the scope set replaces the app's existing workspace credentials. See [when credentials become invalid](https://linear.app/developers/oauth-2-0-authentication#when-credentials-become-invalid).
- Both modes print JSON with `access_token`, `expires_at` in epoch seconds, and `scope`. The command returns the grant as a space-separated string, including when an older app receives an array. Compare the grant with the scopes you intend to publish. See [client credentials tokens](https://linear.app/developers/oauth-2-0-authentication#client-credentials-tokens).
- The command never stores the minted token. Opt-in [request journaling](request-journal.md) and rate-limit holds still apply.
- A reply without a usable grant fails with `linear-auth: token=missing-scope`.

## Delegation scope

- Set `LINEAR_APP_ASSIGNABLE_CLIENT_ID` to the delegation app's client ID alongside the pair in its private env file. Use the literal ID when `LINEAR_CLIENT_ID` is a 1Password reference.
- A match with the resolved client ID adds `app:assignable` to the default scope for minting, first use and renewal. An unset or different ID keeps the default scope set in `scripts/lib/auth.sh`. See [agent scopes](https://linear.app/developers/agents#actor-and-scopes).
- Coordinate every process that mints for the same app in the workspace before changing the scope set. Linear replaces the app's existing credentials in that workspace on the first mint with the new set. See [when credentials become invalid](https://linear.app/developers/oauth-2-0-authentication#when-credentials-become-invalid).
- If a mint host publishes `LINEAR_APP_TOKEN`, distribute the new token after the change.
- From the app's configured checkout, run `linear.sh users me` after minting or publishing the token. Check that the ID matches the intended workspace installation and that `app` and `assignable` are both `true`.
- After a delegation write, use `linear.sh issues get <ID>` to check the app in `delegate` and the accountable person in `assignee`.

## Client-pair token store

Without `LINEAR_APP_TOKEN`, the client-pair API path mints a token on the first request that needs one. It keeps the token with its expiry in a private per-user file, replaced atomically.

- The file is `kendex/linear-oauth/<fingerprint>.json` under `XDG_CACHE_HOME`, or else `~/.cache`.
- A session with neither set, or one that cannot write that directory, keeps the file in `kendex-linear-oauth-<uid>/` under `TMPDIR` (else `/tmp`) instead. A sandbox held to its workspace and temporary directory is such a session.
- Each invocation reads and stores the token in one directory: the first of the two that this user owns and can write, probed with a write.
- A token in a directory the invocation cannot write is never read, so a revoked token there cannot shadow its renewal.
- A symlink or another user's directory is never used.
- The fingerprint covers the pair and its effective scope set, so a token minted under another set is never reused.
- Every later request and invocation reuses that token until a minute before it expires, which keeps the application under Linear's cap on active client-credentials tokens.
- An HTTP 401 renews it once and writes the renewal back.
- When neither directory qualifies, or the store into the chosen one fails, the request still runs on the minted token. Only the reuse is lost.
- In that case stderr carries one `linear-auth: token-store=failed` line naming each directory tried and its cause (`mkdir-failed`, `symlink`, `not-owned`, `not-writable`, `write-failed`).
- A mint is retried and reports a rate limit as every request does.

## Attribution

- Application tokens attribute issue creation, comments and state changes to the application.
- Linear also supports `createAsUser` and `displayIconUrl` on `issueCreate` and `commentCreate`, with no additional request.
- This skill has no lane name or avatar input, so it keeps application attribution. See [OAuth actor authorization](https://linear.app/developers/oauth-actor-authorization).
