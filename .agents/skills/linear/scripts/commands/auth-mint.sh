#!/usr/bin/env bash
# Mint application token JSON for a host that publishes LINEAR_APP_TOKEN.
set -euo pipefail
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
mode=default
case "${1:-}" in
    --help|-h|help)
        cat <<'EOF'
Usage: auth-mint [--read-and-comment]

Requires LINEAR_CLIENT_ID and LINEAR_CLIENT_SECRET (op:// supported).
Prints {"access_token": ..., "expires_at": ..., "scope": ...}.
The expiry is in epoch seconds. The scope is Linear's grant as a space-separated string.
--read-and-comment requests exactly read,comments:create. Use a dedicated app
that always mints with these scopes. Changing scopes replaces that app's
existing workspace credentials.
Without the flag, requests read,write,issues:create,comments:create,
timeSchedule:write,initiative:read,initiative:write,customer:read,
customer:write. Set LINEAR_APP_ASSIGNABLE_CLIENT_ID to the delegation app's
client ID to add app:assignable to that app's default mints.
Ignores other credentials and never stores the minted token.
Request journaling and rate-limit holds still apply.
EOF
        exit 0 ;;
    --read-and-comment) mode=read-and-comment; shift ;;
esac
if (( $# != 0 )); then
    echo '{"error":"linear-auth: mint=unknown-option. Run auth-mint --help."}' >&2
    exit 1
fi
# Minting resolves only the pair, even when an unused token cannot resolve.
export LINEAR_SKIP_API_KEY_RESOLUTION=1
source "$SCRIPT_DIR/../lib/common.sh"
linear_mint_token "$mode"
