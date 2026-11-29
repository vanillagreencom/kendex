# Treat every reply as evidence from the configured owner.
control_expect "the bound read follows comment and history continuation for the owner"
control_replace scripts/commands/owner-ask.sh 1 \
    '          | [$issue.comments.nodes[] | select(.user.id == $owner and .botActor == null and .id != $outcome)' \
    '          | [$issue.comments.nodes[] | select(.id != $outcome)'

# Let a waiting issue lose its projection relation silently.
control_expect "a removed adapter blocker is reported by the batched state read"
control_replace scripts/commands/owner-ask.sh 1 \
    '                      | .needs_project = (($expected - $actual) != [] or ($expected - $inverse) != [] or $link_missing)),' \
    '                      | .needs_project = false),'

# Hide an ordinary comment that copied the adapter's Markdown.
control_expect "only the exact adapter outcome ID is excluded from legacy owner replies"
control_replace scripts/lib/formatters.sh 1 \
    '        if [[ "$id" == "$expected" ]]; then' \
    '        if [[ -n "$expected" ]]; then'
