control_expect "done cancels the named item after its replacement completes"
control_replace scripts/commands/issues.sh 1 \
    '        if ! complete_superseded_issues "$replacement" "${description%.}" "$source_uuid"; then' \
    '        if false && ! complete_superseded_issues "$replacement" "${description%.}" "$source_uuid"; then'

# Execute comments.sh directly for the supersession disposition comment. Under
# a Bash its shebang names that refuses, as macOS /bin/bash 3.2 does, the
# superseded item is neither commented on nor canceled.
control_expect "done comments naming the replacement before cancellation"
control_replace scripts/commands/issues.sh 1 \
    '    if diagnostics=$({ "$BASH" "$SCRIPT_DIR/comments.sh" create "$target" --id "$id" --body "Superseded by $replacement." |' \
    '    if diagnostics=$({ "$SCRIPT_DIR/comments.sh" create "$target" --id "$id" --body "Superseded by $replacement." |'
