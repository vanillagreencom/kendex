# Drop the state type from the live projection, so the live reads lose the
# field the open/closed decision is made on.
control_expect "live bundle root filters by state type"
control_expect "production inverse projection requests state type"
control_replace scripts/lib/formatters.sh 1 \
    'readonly ISSUE_BLOCKED_BY_NODE_FIELDS='"'"'id type issue { id identifier title description state { name type } team { id } }'"'"'' \
    'readonly ISSUE_BLOCKED_BY_NODE_FIELDS='"'"'id type issue { id identifier title description state { name } team { id } }'"'"''

# The bundle root loses its launch field, the one the launch gate reads.
control_expect "live bundle root names launch blockers"
control_replace scripts/lib/formatters.sh 1 \
    '            blocked_by_launch: issue_blocked_by_launch_ids(.issue.inverseRelations.nodes),' \
    '            blocked_by_launch_dropped: null,'

# A bundled node loses its launch field.
control_expect "live bundle child names launch blockers"
control_replace scripts/lib/formatters.sh 1 \
    '                blocked_by_launch: issue_blocked_by_launch_ids($node.inverseRelations.nodes)' \
    '                blocked_by_launch_dropped: null'

# The safe list, the overseer's list read, loses its launch field. The
# heartbeat's owed selection has its own control in issues-list-filters.
control_expect "safe list launch blockers for Verifying"
control_replace scripts/lib/formatters.sh 1 \
    '        blocked_by_launch: issue_blocked_by_launch_ids(.inverseRelations.nodes),' \
    '        blocked_by_launch_dropped: null,'
